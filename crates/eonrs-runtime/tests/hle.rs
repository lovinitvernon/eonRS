//! HLE kernel/service smoke tests driven the way lifted code drives them: registers + the
//! IPC command buffer at TLS+0x80, then `rt.hle_svc`.

use eonrs_runtime::hle::{BootConfig, CallStatus, Os, TLS_BASE};
use eonrs_runtime::{CpuState, GuestMemory, Halt, RuntimeCtx};

fn setup(romfs: Option<std::path::PathBuf>) -> (CpuState, GuestMemory, RuntimeCtx) {
    let mut mem = GuestMemory::new_paged();
    mem.pages().map_new(TLS_BASE, 0x1000);
    mem.pages().map_new(0x0800_0000, 0x1000); // scratch buffers
    let cfg = BootConfig { romfs_dir: romfs, log_limit: 0 };
    let rt = RuntimeCtx { os: Some(Box::new(Os::new(&cfg, &[]))), ..Default::default() };
    let cpu = CpuState { tpidruro: TLS_BASE, ..Default::default() };
    (cpu, mem, rt)
}

fn cmd(mem: &mut GuestMemory, words: &[u32]) {
    for (i, &w) in words.iter().enumerate() {
        mem.write_u32(TLS_BASE + 0x80 + 4 * i as u32, w);
    }
}

fn reply(mem: &GuestMemory, i: u32) -> u32 {
    mem.read_u32(TLS_BASE + 0x80 + 4 * i)
}

fn ipc(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx, handle: u32, words: &[u32]) {
    cmd(mem, words);
    cpu.r[0] = handle;
    rt.hle_svc(0x32, cpu, mem);
    assert_eq!(cpu.r[0], 0, "SendSyncRequest itself succeeds");
}

fn connect_srv(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx) -> u32 {
    mem.write_bytes(0x0800_0000, b"srv:\0");
    cpu.r[1] = 0x0800_0000;
    rt.hle_svc(0x2D, cpu, mem);
    assert_eq!(cpu.r[0], 0);
    cpu.r[1]
}

fn get_service(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx, srv: u32, name: &str) -> u32 {
    let mut raw = [0u8; 8];
    raw[..name.len()].copy_from_slice(name.as_bytes());
    let w0 = u32::from_le_bytes(raw[..4].try_into().unwrap());
    let w1 = u32::from_le_bytes(raw[4..].try_into().unwrap());
    ipc(cpu, mem, rt, srv, &[0x0005_0100, w0, w1, name.len() as u32, 0]);
    assert_eq!(reply(mem, 1), 0);
    reply(mem, 3)
}

#[test]
fn srv_fs_romfs_read_and_logging() {
    let dir = std::env::temp_dir().join(format!("eonrs-hle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("hello.bin"), b"0123456789").unwrap();
    let (mut cpu, mut mem, mut rt) = setup(Some(dir.clone()));

    let srv = connect_srv(&mut cpu, &mut mem, &mut rt);
    ipc(&mut cpu, &mut mem, &mut rt, srv, &[0x0001_0002, 0x20, 0]);
    let fs = get_service(&mut cpu, &mut mem, &mut rt, srv, "fs:USER");

    // OpenFileDirectly(archive 3 = RomFS, empty paths) -> the level-3 image.
    ipc(&mut cpu, &mut mem, &mut rt, fs, &[0x0803_0204, 0, 3, 1, 1, 2, 12, 1, 0, 0x6, 0x0800_0200, 0x3, 0x0800_0200]);
    assert_eq!(reply(&mem, 1), 0);
    let file = reply(&mem, 3);
    // Read the 0x28-byte RomFS header.
    ipc(&mut cpu, &mut mem, &mut rt, file, &[0x0802_00C2, 0, 0, 0x28, 0x28C, 0x0800_0100]);
    assert_eq!(reply(&mem, 1), 0);
    assert_eq!(reply(&mem, 2), 0x28);
    assert_eq!(mem.read_u32(0x0800_0100), 0x28, "level-3 header size");

    // Heap commit maps memory.
    cpu.r = [3, 0x0800_1000, 0, 0x2000, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    rt.hle_svc(0x01, &mut cpu, &mut mem);
    assert_eq!((cpu.r[0], cpu.r[1]), (0, 0x0800_1000));
    mem.write_u32(0x0800_2FFC, 7);

    // Unknown service command: answered with success and logged as unimplemented.
    let ac = get_service(&mut cpu, &mut mem, &mut rt, srv, "ac:u");
    ipc(&mut cpu, &mut mem, &mut rt, ac, &[0x000D_0000]);
    assert_eq!(reply(&mem, 1), 0);
    let os = rt.os.as_ref().unwrap();
    let first = os.first_unimplemented.as_ref().expect("logged");
    assert_eq!(first.name, "ac:u::0x000D");
    assert_eq!(first.status, CallStatus::Unimplemented);
    assert!(os.log.iter().any(|c| c.name == "fs:USER::OpenFileDirectly" && c.status == CallStatus::Handled));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn infinite_wait_on_unsignalled_event_halts() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    cpu.r[1] = 0;
    rt.hle_svc(0x17, &mut cpu, &mut mem); // CreateEvent
    let ev = cpu.r[1];
    cpu.r[0] = ev;
    cpu.r[2] = 0;
    cpu.r[3] = 0; // timeout 0 -> immediate timeout result
    rt.hle_svc(0x24, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], eonrs_runtime::hle::RESULT_TIMEOUT);
    cpu.r[0] = ev;
    cpu.r[2] = u32::MAX;
    cpu.r[3] = u32::MAX; // forever
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.hle_svc(0x24, &mut cpu, &mut mem)));
    match r.unwrap_err().downcast_ref::<Halt>() {
        Some(Halt::Kernel(msg)) => assert!(msg.contains("blocks forever"), "{msg}"),
        other => panic!("unexpected {other:?}"),
    }
    assert!(rt.os.is_some(), "os survives a halt for reporting");
}
