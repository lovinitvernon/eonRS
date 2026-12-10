//! HLE kernel/service smoke tests driven the way lifted code drives them: registers + the
//! IPC command buffer at TLS+0x80, then `rt.hle_svc`.

use eonrs_runtime::hle::{BootConfig, CallStatus, Os, TLS_BASE};
use eonrs_runtime::{CpuState, GuestMemory, Halt, Rt, RuntimeCtx};

fn setup(romfs: Option<std::path::PathBuf>) -> (CpuState, GuestMemory, RuntimeCtx) {
    let mut mem = GuestMemory::new_paged();
    mem.pages().map_new(TLS_BASE, 0x1000);
    mem.pages().map_new(0x0800_0000, 0x1000); // scratch buffers
    let cfg = BootConfig { romfs_dir: romfs, log_limit: 0, ..Default::default() };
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

const EV_SLOT: u32 = 0x0800_0100;
const MARK: u32 = 0x0800_0104;

/// Guest thread body: signal the event whose handle main stored, mark, exit.
fn signalling_thread(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut dyn Rt) {
    mem.write_u32(MARK, cpu.r[0]); // thread argument
    cpu.r[0] = mem.read_u32(EV_SLOT);
    rt.hle_svc(0x18, cpu, mem); // SignalEvent
    rt.hle_svc(0x09, cpu, mem); // ExitThread: never returns
    unreachable!("ExitThread returned");
}

/// Guest thread body that blocks forever on a second event.
fn blocked_thread(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut dyn Rt) {
    cpu.r[0] = mem.read_u32(EV_SLOT + 0x10);
    cpu.r[2] = u32::MAX;
    cpu.r[3] = u32::MAX;
    rt.hle_svc(0x24, cpu, mem);
}

fn create_event(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx) -> u32 {
    cpu.r[1] = 0;
    rt.hle_svc(0x17, cpu, mem);
    cpu.r[1]
}

fn create_thread(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx, entry: u32, arg: u32) {
    cpu.r[0] = 0x30;
    cpu.r[1] = entry;
    cpu.r[2] = arg;
    cpu.r[3] = 0x0800_0F00;
    rt.hle_svc(0x08, cpu, mem);
    assert_eq!(cpu.r[0], 0);
}

fn wait_forever(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx, h: u32) {
    cpu.r[0] = h;
    cpu.r[2] = u32::MAX;
    cpu.r[3] = u32::MAX;
    rt.hle_svc(0x24, cpu, mem);
}

#[test]
fn created_thread_runs_when_main_blocks() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    rt.dispatch.register(0x0050_0000, signalling_thread);
    let ev = create_event(&mut cpu, &mut mem, &mut rt);
    mem.write_u32(EV_SLOT, ev);
    create_thread(&mut cpu, &mut mem, &mut rt, 0x0050_0000, 0xAB);
    assert_eq!(mem.read_u32(MARK), 0, "a new thread does not preempt its creator");
    wait_forever(&mut cpu, &mut mem, &mut rt, ev);
    assert_eq!(cpu.r[0], 0, "wait satisfied by the other thread");
    assert_eq!(mem.read_u32(MARK), 0xAB, "thread ran with its argument");
    let os = rt.os.as_ref().unwrap();
    let threads = os.sched.threads();
    assert_eq!(threads.len(), 2);
    assert!(threads[1].done, "thread 2 exited");
    assert!(os.sched.switches() >= 2);
}

/// A zero-timeout wait is a poll: it answers at once and lets no other thread run, so
/// a worker cannot finish between two polls the caller makes back to back. (ORAS polls
/// its file-loader thread twice in one function; a yield between them made it skip a
/// load and crash entering the player's house.)
#[test]
fn polling_a_wait_does_not_let_other_threads_run() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    rt.dispatch.register(0x0050_0000, signalling_thread);
    let ev = create_event(&mut cpu, &mut mem, &mut rt);
    mem.write_u32(EV_SLOT, ev);
    create_thread(&mut cpu, &mut mem, &mut rt, 0x0050_0000, 0xAB);
    for _ in 0..3 {
        cpu.r[0] = ev;
        cpu.r[2] = 0;
        cpu.r[3] = 0;
        rt.hle_svc(0x24, &mut cpu, &mut mem);
        assert_eq!(cpu.r[0], eonrs_runtime::hle::RESULT_TIMEOUT);
        assert_eq!(mem.read_u32(MARK), 0, "the worker has not run");
    }
    // Blocking is what lets it run.
    wait_forever(&mut cpu, &mut mem, &mut rt, ev);
    assert_eq!((cpu.r[0], mem.read_u32(MARK)), (0, 0xAB));
}

#[test]
fn all_threads_blocked_is_reported() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    rt.dispatch.register(0x0050_0000, blocked_thread);
    let a = create_event(&mut cpu, &mut mem, &mut rt);
    let b = create_event(&mut cpu, &mut mem, &mut rt);
    mem.write_u32(EV_SLOT + 0x10, b);
    create_thread(&mut cpu, &mut mem, &mut rt, 0x0050_0000, 0);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wait_forever(&mut cpu, &mut mem, &mut rt, a)));
    match r.unwrap_err().downcast_ref::<Halt>() {
        Some(Halt::Kernel(msg)) => assert!(msg.contains("every guest thread is blocked") && msg.contains("thread 2"), "{msg}"),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn get_shared_font_relocates_once() {
    use eonrs_loader::sysfont;
    let block = sysfont::build_shared_font_block(&sysfont::sample_font()).unwrap().block;
    let font_len = sysfont::sample_font().len();
    let mut mem = GuestMemory::new_paged();
    mem.pages().map_new(TLS_BASE, 0x1000);
    mem.pages().map_new(0x0800_0000, 0x1000);
    let cfg = BootConfig { shared_font: Some(block), ..Default::default() };
    let mut rt = RuntimeCtx { os: Some(Box::new(Os::new(&cfg, &[]))), ..Default::default() };
    let mut cpu = CpuState { tpidruro: TLS_BASE, ..Default::default() };
    let srv = connect_srv(&mut cpu, &mut mem, &mut rt);
    let apt = get_service(&mut cpu, &mut mem, &mut rt, srv, "APT:U");
    let mut handles = vec![];
    for _ in 0..2 {
        ipc(&mut cpu, &mut mem, &mut rt, apt, &[0x0044_0000]);
        assert_eq!(reply(&mem, 1), 0);
        assert_eq!(reply(&mem, 2), 0x1800_0000);
        handles.push(reply(&mem, 4));
        let bytes: Vec<u8> = (0..(0x80 + font_len) as u32).map(|i| mem.read_u8(0x1800_0000 + i)).collect();
        assert_eq!(&bytes[0..4], &2u32.to_le_bytes(), "status: loaded");
        assert_eq!(&bytes[0x80..0x84], b"CFNU");
        sysfont::check_pointers(&bytes, 0x1800_0080).expect("pointers address the mapped font");
    }
    assert_eq!(handles[0], handles[1], "one block, relocated once");
    let os = rt.os.as_ref().unwrap();
    assert!(os.log.iter().any(|c| c.name.ends_with("GetSharedFont") && c.status == CallStatus::Handled));
}

#[test]
fn linear_heap_base_follows_exheader_kernel_version() {
    use eonrs_runtime::hle::{linear_base_for_kernel, LINEAR_BASE, LINEAR_BASE_OLD};
    assert_eq!(linear_base_for_kernel(0x0227), LINEAR_BASE_OLD); // ORAS: kernel 2.39
    assert_eq!(linear_base_for_kernel(0x022C), LINEAR_BASE);
    for (version, base) in [(Some(0x0227u16), 0x1400_0000u32), (None, 0x3000_0000)] {
        let mut mem = GuestMemory::new_paged();
        let cfg = BootConfig { kernel_version: version, ..Default::default() };
        let mut rt = RuntimeCtx { os: Some(Box::new(Os::new(&cfg, &[]))), ..Default::default() };
        let mut cpu = CpuState::default();
        // ControlMemory(COMMIT | LINEAR, addr 0, size 0x2000, RW)
        cpu.r = [0x1_0003, 0, 0, 0x2000, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        rt.hle_svc(0x01, &mut cpu, &mut mem);
        assert_eq!((cpu.r[0], cpu.r[1]), (0, base));
        mem.write_u32(base + 0x1FFC, 1);
        // GetProcessInfo(20): linear address -> physical offset
        cpu.r = [0, 0xFFFF_8001, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        rt.hle_svc(0x2B, &mut cpu, &mut mem);
        let offset = (u64::from(cpu.r[2]) << 32 | u64::from(cpu.r[1])) as i64;
        assert_eq!(offset, 0x2000_0000 - i64::from(base), "signed linear-to-physical offset");
    }
}

/// ORAS maps the shared font with `svcMapMemoryBlock(handle, 0, ...)`. Address 0 means the
/// block's own address (0x18000000); it used to alias 3.2 MB of font over 0x0-0x332000,
/// replacing code.bin's .text and literal pools.
#[test]
fn map_memory_block_at_zero_uses_the_blocks_own_address() {
    use eonrs_loader::sysfont;
    let block = sysfont::build_shared_font_block(&sysfont::sample_font()).unwrap().block;
    let mut mem = GuestMemory::new_paged();
    mem.pages().map_new(TLS_BASE, 0x1000);
    mem.pages().map_new(0x0800_0000, 0x1000);
    mem.pages().map_new(0x0010_0000, 0x0004_1000); // "code.bin"
    mem.write_u32(0x0014_02CC, 0x1774); // a literal-pool word
    let cfg = BootConfig { shared_font: Some(block), ..Default::default() };
    let mut rt = RuntimeCtx { os: Some(Box::new(Os::new(&cfg, &[]))), ..Default::default() };
    let mut cpu = CpuState { tpidruro: TLS_BASE, ..Default::default() };
    let srv = connect_srv(&mut cpu, &mut mem, &mut rt);
    let apt = get_service(&mut cpu, &mut mem, &mut rt, srv, "APT:A");
    ipc(&mut cpu, &mut mem, &mut rt, apt, &[0x0044_0000]);
    let font = reply(&mem, 4);

    cpu.r[0] = font;
    cpu.r[1] = 0;
    cpu.r[2] = 1;
    rt.hle_svc(0x1F, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], 0, "maps (already mapped) at 0x18000000");
    assert_eq!(mem.read_u32(0x0014_02CC), 0x1774, "code untouched");
    assert!(!mem.pages().is_mapped(0), "nothing mapped at address 0");
    assert_eq!(mem.read_u32(0x1800_0000), 2, "font header at its own address");

    // A title's own block has no address of its own: address 0 is refused.
    cpu.r = [0, 0, 0x1000, 3, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    rt.hle_svc(0x1E, &mut cpu, &mut mem); // CreateMemoryBlock
    let own = cpu.r[1];
    cpu.r[0] = own;
    cpu.r[1] = 0;
    rt.hle_svc(0x1F, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], eonrs_runtime::hle::RESULT_INVALID_ADDRESS);
    // ...and so is mapping it over live pages.
    cpu.r[0] = own;
    cpu.r[1] = 0x0014_0000;
    rt.hle_svc(0x1F, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], eonrs_runtime::hle::RESULT_INVALID_ADDRESS);
    assert_eq!(mem.read_u32(0x0014_02CC), 0x1774);
    // A free address works.
    cpu.r[0] = own;
    cpu.r[1] = 0x1000_0000;
    rt.hle_svc(0x1F, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], 0);
    assert!(mem.pages().is_mapped(0x1000_0000));
}

/// The GSP interrupt event is signalled by VBlank (60 Hz): each wait delivers one
/// PDC0/PDC1 pair and moves system time on by one frame.
#[test]
fn gsp_vblank_wait_delivers_one_frame() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    let srv = connect_srv(&mut cpu, &mut mem, &mut rt);
    let gsp = get_service(&mut cpu, &mut mem, &mut rt, srv, "gsp::Gpu");
    cpu.r[1] = 0;
    rt.hle_svc(0x17, &mut cpu, &mut mem); // CreateEvent
    let ev = cpu.r[1];
    ipc(&mut cpu, &mut mem, &mut rt, gsp, &[0x0013_0042, 1, 0, ev]);
    assert_eq!(reply(&mem, 1), 0x2A07);
    let block = reply(&mem, 4);
    cpu.r[0] = block;
    cpu.r[1] = 0x1000_2000;
    rt.hle_svc(0x1F, &mut cpu, &mut mem); // MapMemoryBlock
    assert_eq!(cpu.r[0], 0);
    let t0 = rt.os.as_ref().unwrap().tick;
    for frame in 1..=2u32 {
        cpu.r[0] = ev;
        cpu.r[2] = u32::MAX;
        cpu.r[3] = u32::MAX;
        rt.hle_svc(0x24, &mut cpu, &mut mem); // WaitSynchronization1, forever
        assert_eq!(cpu.r[0], 0, "no other thread: the next VBlank arrives at once");
        assert_eq!(u32::from(mem.read_u8(0x1000_2001)), 2 * frame, "PDC0+PDC1 queued");
    }
    let os = rt.os.as_ref().unwrap();
    assert_eq!(os.vblanks, 2);
    assert_eq!(os.tick - t0, 2 * (eonrs_runtime::hle::ARM11_TICKS_PER_SEC / 60));
}

/// TriggerCmdReqQueue runs the GX command queue in GSP shared memory: DMA and memory fill
/// (both on process virtual addresses, as ORAS passes 0x1F000000 for VRAM) are carried out, every command raises its completion interrupt, and the interrupt
/// thread picks the completions up without waiting for a VBlank.
#[test]
fn gsp_command_queue_completes_with_interrupts() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    mem.pages().map_new(0x1F00_0000, 0x1000); // VRAM
    let srv = connect_srv(&mut cpu, &mut mem, &mut rt);
    let gsp = get_service(&mut cpu, &mut mem, &mut rt, srv, "gsp::Gpu");
    cpu.r[1] = 0;
    rt.hle_svc(0x17, &mut cpu, &mut mem);
    let ev = cpu.r[1];
    ipc(&mut cpu, &mut mem, &mut rt, gsp, &[0x0013_0042, 1, 0, ev]);
    cpu.r[0] = reply(&mem, 4);
    cpu.r[1] = 0x1000_2000;
    rt.hle_svc(0x1F, &mut cpu, &mut mem);
    let shm = 0x1000_2000;

    mem.write_bytes(0x0800_0000, b"0123456789abcdef");
    let cmds: [[u32; 8]; 3] = [
        [0, 0x0800_0000, 0x0800_0800, 16, 0, 0, 0, 0],                      // RequestDma
        [2, 0x1F00_0000, 0x1122_3344, 0x1F00_0010, 0, 0, 0, 0x0201],        // MemoryFill, 32-bit (virtual addresses)
        [1, 0x1400_0000, 0x100, 0, 0, 0, 0, 0],                             // SubmitGpuCmdList
    ];
    for (i, c) in cmds.iter().enumerate() {
        for (j, w) in c.iter().enumerate() {
            mem.write_u32(shm + 0x820 + 0x20 * i as u32 + 4 * j as u32, *w);
        }
    }
    mem.write_u8(shm + 0x801, 3);
    ipc(&mut cpu, &mut mem, &mut rt, gsp, &[0x000C_0000]);
    assert_eq!(reply(&mem, 1), 0);

    let mut copied = [0u8; 16];
    mem.read_bytes(0x0800_0800, &mut copied);
    assert_eq!(&copied, b"0123456789abcdef", "DMA copied");
    assert_eq!(mem.read_u32(0x1F00_000C), 0x1122_3344, "VRAM filled");
    assert_eq!(mem.read_u32(0x1F00_0010), 0, "fill end is exclusive");
    assert_eq!((mem.read_u8(shm + 0x800), mem.read_u8(shm + 0x801)), (3, 0), "queue consumed");
    let ids: Vec<u8> = (0..3).map(|i| mem.read_u8(shm + 0xC + i)).collect();
    assert_eq!(ids, [6, 0, 5], "DMA, PSC0, P3D");
    assert_eq!(mem.read_u8(shm + 1), 3);

    cpu.r[0] = ev;
    cpu.r[2] = u32::MAX;
    cpu.r[3] = u32::MAX;
    rt.hle_svc(0x24, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], 0);
    assert_eq!(rt.os.as_ref().unwrap().vblanks, 0, "completions are not VBlanks");
}

/// The linear heap address, `GetProcessInfo(20)` and the address translation the GSP/DSP
/// use must agree: `paddr = vaddr + offset` for every linear allocation, VRAM sits at
/// 0x1F000000 <-> 0x18000000, and translation round-trips. (The old runtime used
/// 0x14000000/+0x0C000000 everywhere; a mismatch here sends GPU work to the wrong frames.)
#[test]
fn linear_heap_process_info_and_gsp_translation_agree() {
    for version in [Some(0x0227u16), Some(0x022C), None] {
        let mut mem = GuestMemory::new_paged();
        let cfg = BootConfig { kernel_version: version, ..Default::default() };
        let mut rt = RuntimeCtx { os: Some(Box::new(Os::new(&cfg, &[]))), ..Default::default() };
        let mut cpu = CpuState::default();
        cpu.r = [0x1_0003, 0, 0, 0x3000, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        rt.hle_svc(0x01, &mut cpu, &mut mem);
        let (first, _) = (cpu.r[1], ());
        cpu.r = [0x1_0003, 0, 0, 0x1000, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        rt.hle_svc(0x01, &mut cpu, &mut mem);
        let second = cpu.r[1];
        assert_eq!(second, first + 0x3000, "linear allocations are contiguous");
        cpu.r = [0, 0xFFFF_8001, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        rt.hle_svc(0x2B, &mut cpu, &mut mem);
        let offset = (u64::from(cpu.r[2]) << 32 | u64::from(cpu.r[1])) as i64;
        let os = rt.os.as_ref().unwrap();
        for v in [first, second, second + 0xFFF] {
            let p = (i64::from(v) + offset) as u32;
            assert_eq!(os.vaddr_to_paddr(v), Some(p), "kernel {version:X?}: 0x{v:08X}");
            assert_eq!(os.paddr_to_vaddr(p), Some(v));
        }
        assert_eq!(os.vaddr_to_paddr(first), Some(0x2000_0000), "linear heap starts at FCRAM base");
        assert_eq!(os.vaddr_to_paddr(0x1F00_0100), Some(0x1800_0100), "VRAM");
        assert_eq!(os.paddr_to_vaddr(0x185F_FFFF), Some(0x1F5F_FFFF));
        assert_eq!(os.vaddr_to_paddr(0x0800_0000), None, "the normal heap has no linear mapping");
    }
}

fn svc_event(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx) -> u32 {
    cpu.r[1] = 0;
    rt.hle_svc(0x17, cpu, mem);
    cpu.r[1]
}

/// dsp::DSP: component load, interrupt/semaphore events, the audio pipe handshake (the
/// firmware answers a state change with its structure addresses) and one audio frame per
/// ~4.9 ms of emulated time that acknowledges source configurations, outputs silence and
/// signals the audio interrupt and semaphore events.
#[test]
fn dsp_audio_pipe_handshake_and_frames() {
    use eonrs_runtime::hle::dsp::{region_offset, REGIONS, STRUCT_ADDRESSES};
    use eonrs_runtime::hle::TICKS_PER_AUDIO_FRAME;
    let (mut cpu, mut mem, mut rt) = setup(None);
    mem.pages().map_new(REGIONS[0], 0x8000);
    mem.pages().map_new(REGIONS[1], 0x8000);
    let srv = connect_srv(&mut cpu, &mut mem, &mut rt);
    let dsp = get_service(&mut cpu, &mut mem, &mut rt, srv, "dsp::DSP");

    ipc(&mut cpu, &mut mem, &mut rt, dsp, &[0x0011_00C2, 0xC288, 0xFF, 0x1_00FF, 0xC288A, 0x0800_0000]);
    assert_eq!([reply(&mem, 0), reply(&mem, 1), reply(&mem, 2), reply(&mem, 3), reply(&mem, 4)], [0x0011_0082, 0, 1, 0xC288A, 0x0800_0000]);

    let irq = svc_event(&mut cpu, &mut mem, &mut rt);
    ipc(&mut cpu, &mut mem, &mut rt, dsp, &[0x0015_0082, 2, 2, 0, irq]);
    assert_eq!(reply(&mem, 1), 0);
    ipc(&mut cpu, &mut mem, &mut rt, dsp, &[0x0016_0000]);
    assert_eq!((reply(&mem, 0), reply(&mem, 1)), (0x0016_0042, 0));
    let sem = reply(&mem, 3);
    assert_ne!(sem, 0);
    assert_ne!(sem, irq, "the semaphore event is the DSP's own, not the interrupt event");

    // ConvertProcessAddressFromDspDram: the frame counter of region 0.
    ipc(&mut cpu, &mut mem, &mut rt, dsp, &[0x000C_0040, 0xBFF0]);
    assert_eq!((reply(&mem, 1), reply(&mem, 2)), (0, 0x1FF5_7FE0));

    // Before the pipe handshake no frames run and the interrupt never comes.
    assert_eq!(rt.os.as_ref().unwrap().dsp.frames, 0);

    // WriteProcessPipe(2, 4 bytes: initialise)
    mem.write_u32(0x0800_0100, 0);
    ipc(&mut cpu, &mut mem, &mut rt, dsp, &[0x000D_0082, 2, 4, 0x4_0002 | (4 << 14), 0x0800_0100]);
    assert_eq!(reply(&mem, 1), 0);
    ipc(&mut cpu, &mut mem, &mut rt, dsp, &[0x000F_0080, 2, 0]);
    assert_eq!(reply(&mem, 2), 32, "count + 15 addresses");
    // ReadPipeIfPossible(2, 0, 32) into static buffer 0.
    mem.write_u32(TLS_BASE + 0x180, (32 << 14) | 2);
    mem.write_u32(TLS_BASE + 0x184, 0x0800_0200);
    ipc(&mut cpu, &mut mem, &mut rt, dsp, &[0x0010_00C0, 2, 0, 32]);
    assert_eq!((reply(&mem, 1), reply(&mem, 2), reply(&mem, 4)), (0, 32, 0x0800_0200));
    assert_eq!(mem.read_u16(0x0800_0200), 15);
    assert_eq!(mem.read_u16(0x0800_0202), 0xBFF0);
    assert_eq!(mem.read_u16(0x0800_0204), 0x9E92);
    assert!(matches!(rt.os.as_ref().unwrap().handles.get(&irq), Some(eonrs_runtime::hle::KObj::Event { signaled: true, .. })), "pipe interrupt raised");
    cpu.r[0] = irq;
    rt.hle_svc(0x19, &mut cpu, &mut mem); // ClearEvent

    // The title fills region 1 (newer frame counter): source 3 enabled, sync 7, buffer 5.
    let r1 = REGIONS[1];
    mem.write_u16(REGIONS[0] + region_offset(STRUCT_ADDRESSES[0]), 1);
    mem.write_u16(r1 + region_offset(STRUCT_ADDRESSES[0]), 2);
    let cfg = r1 + region_offset(STRUCT_ADDRESSES[1]) + 3 * 0xC0;
    // Dirty: enable (16), sync count (28), embedded buffer (30) of 0x1000 samples.
    mem.write_u32(cfg, 0x5001_0000);
    mem.write_u16(cfg + 0xA0, 1);
    mem.write_u16(cfg + 0xA2, 7);
    mem.write_u16(cfg + 0xB0, 0);
    mem.write_u16(cfg + 0xB2, 0x1000);
    mem.write_u16(cfg + 0xBE, 5);
    mem.write_u32(cfg + 0xA4, 0x0000_1234); // play_position, not the enable flag
    mem.write_u16(cfg + 0xBC, 0x0009); // ADPCM/loop flags, not the buffer id
    let samples = r1 + region_offset(STRUCT_ADDRESSES[6]);
    mem.write_u32(samples, 0xDEAD_BEEF);

    // Waiting on the audio interrupt (no other thread) moves time to the next frame.
    let t0 = rt.os.as_ref().unwrap().tick;
    cpu.r[0] = irq;
    cpu.r[2] = u32::MAX;
    cpu.r[3] = u32::MAX;
    rt.hle_svc(0x24, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], 0);
    let os = rt.os.as_ref().unwrap();
    assert_eq!(os.dsp.frames, 1);
    assert!(os.tick - t0 <= TICKS_PER_AUDIO_FRAME);
    assert_eq!(os.dsp.last_region, Some(1));
    let st = r1 + region_offset(STRUCT_ADDRESSES[2]) + 3 * 12;
    assert_eq!((mem.read_u8(st), mem.read_u16(st + 2), mem.read_u16(st + 8)), (1, 7, 5), "voice on, sync echoed, embedded buffer 5 started");
    assert_eq!(mem.read_u32(cfg), 0, "dirty flags acknowledged");
    assert_eq!(mem.read_u32(samples), 0, "silence");
    assert!(matches!(os.handles.get(&sem), Some(eonrs_runtime::hle::KObj::Event { signaled: true, .. })), "semaphore event once per frame");

    // Frames keep coming with emulated time: ~5 ms of sleep is one more frame.
    cpu.r[0] = 5_000_000;
    cpu.r[1] = 0;
    rt.hle_svc(0x0A, &mut cpu, &mut mem);
    rt.hle_svc(0x28, &mut cpu, &mut mem);
    assert_eq!(rt.os.as_ref().unwrap().dsp.frames, 2);
}

/// GX display transfer: 8x8-tiled RGBA8 to linear RGB565 with a vertical flip, and a
/// texture copy with input gaps.
#[test]
fn gx_display_transfer_and_texture_copy() {
    use eonrs_runtime::hle::gsp::{texture_copy, tiled_offset, DisplayTransfer};
    let mut mem = GuestMemory::new_paged();
    mem.pages().map_new(0x1F00_0000, 0x10000);
    mem.pages().map_new(0x1400_0000, 0x10000);
    // 8x8 RGBA8 tiled source: pixel (x, y) red = 32*x, green = 32*y.
    for y in 0..8u32 {
        for x in 0..8u32 {
            let o = tiled_offset(x, y, 8, 4);
            mem.write_bytes(0x1F00_0000 + o, &[0xFF, 0, (32 * y) as u8, (32 * x) as u8]); // A B G R
        }
    }
    let t = DisplayTransfer { src: 0x1F00_0000, dst: 0x1400_0000, in_w: 8, in_h: 8, out_w: 8, out_h: 8, flags: (2 << 12) | 1 };
    assert!(t.run(&mut mem));
    let px = |x: u32, y: u32, mem: &GuestMemory| mem.read_u16(0x1400_0000 + 2 * (y * 8 + x));
    // Flipped: output row 0 is input row 7.
    let expect = |x: u32, y: u32| ((32 * x >> 3) << 11 | (32 * y >> 2) << 5) as u16;
    assert_eq!(px(3, 0, &mem), expect(3, 7));
    assert_eq!(px(5, 6, &mem), expect(5, 1));

    // 2x2 downscale of a constant image keeps the colour.
    let t = DisplayTransfer { src: 0x1F00_0000, dst: 0x1400_1000, in_w: 8, in_h: 8, out_w: 4, out_h: 4, flags: 2 << 24 };
    assert!(t.run(&mut mem));

    // Texture copy: two 16-byte rows with a 16-byte input gap, packed on output.
    mem.write_bytes(0x1F00_2000, &[1; 16]);
    mem.write_bytes(0x1F00_2010, &[9; 16]);
    mem.write_bytes(0x1F00_2020, &[2; 16]);
    assert!(texture_copy(&mut mem, 0x1F00_2000, 0x1400_2000, 32, 1 | (1 << 16), 0));
    let mut out = [0u8; 32];
    mem.read_bytes(0x1400_2000, &mut out);
    assert_eq!(&out[..16], &[1; 16]);
    assert_eq!(&out[16..], &[2; 16]);
    assert!(!texture_copy(&mut mem, 0x0900_0000, 0x1400_2000, 16, 0, 0), "unmapped source refused");
}

#[test]
fn frd_boss_offline_stubs_and_lcd_framebuffer_registers() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    let srv = connect_srv(&mut cpu, &mut mem, &mut rt);
    let frd = get_service(&mut cpu, &mut mem, &mut rt, srv, "frd:u");

    // GetMyFriendKey: success and four zero words, even over stale buffer contents.
    ipc(&mut cpu, &mut mem, &mut rt, frd, &[0x0005_0000, 0xAAAA, 0xBBBB, 0xCCCC, 0xDDDD]);
    assert_eq!(reply(&mem, 0), 0x0005_0140);
    assert_eq!((1..=5).map(|i| reply(&mem, i)).collect::<Vec<_>>(), vec![0; 5]);

    // GetFriendKeyList: zero friends, the receiving static buffer zero-filled.
    mem.write_u32(TLS_BASE + 0x180, (0x40 << 14) | 2);
    mem.write_u32(TLS_BASE + 0x184, 0x0800_0400);
    mem.write_bytes(0x0800_0400, &[0xEE; 0x40]);
    ipc(&mut cpu, &mut mem, &mut rt, frd, &[0x0011_0080, 0, 100]);
    assert_eq!((reply(&mem, 0), reply(&mem, 1), reply(&mem, 2)), (0x0011_0082, 0, 0));
    assert_eq!((reply(&mem, 3), reply(&mem, 4)), ((0x40 << 14) | 2, 0x0800_0400));
    assert_eq!(mem.read_u32(0x0800_043C), 0);

    let boss = get_service(&mut cpu, &mut mem, &mut rt, srv, "boss:U");
    ipc(&mut cpu, &mut mem, &mut rt, boss, &[0x0030_0000]);
    assert_eq!((reply(&mem, 0), reply(&mem, 1)), (0x0030_00C0, 0));

    // Every stub is logged as stubbed, never as unimplemented.
    let os = rt.os.as_ref().unwrap();
    assert!(os.unimplemented_counts.is_empty(), "{:?}", os.unimplemented_counts);
    let stubbed: Vec<&str> = os.log.iter().filter(|c| c.status == CallStatus::Stubbed).map(|c| c.name.as_str()).collect();
    assert_eq!(stubbed, ["frd:u::GetMyFriendKey", "frd:u::GetFriendKeyList", "boss:U::GetStorageEntryInfo"]);

    // WriteHWRegs to the top LCD's framebuffer A (physical FCRAM) and format: the
    // display tracks the virtual address the title sees.
    let gsp = get_service(&mut cpu, &mut mem, &mut rt, srv, "gsp::Gpu");
    mem.write_u32(0x0800_0500, 0x2000_1000);
    ipc(&mut cpu, &mut mem, &mut rt, gsp, &[0x0001_0082, 0x0040_0468, 4, 0x0001_0002, 0x0800_0500]);
    mem.write_u32(0x0800_0500, 0x0000_0001);
    ipc(&mut cpu, &mut mem, &mut rt, gsp, &[0x0001_0082, 0x0040_0470, 4, 0x0001_0002, 0x0800_0500]);
    let os = rt.os.as_ref().unwrap();
    let top = os.display.screens[0].expect("top screen known");
    assert_eq!((top.addr, top.format), (os.linear_base + 0x1000, 1));
    assert!(os.display.screens[1].is_none());
}

#[test]
fn waiting_on_a_live_thread_handle_times_out() {
    // A thread object is signalled only once its thread ends: polling a running thread
    // with timeout 0 (how titles check whether a worker has finished) times out.
    let (mut cpu, mut mem, mut rt) = setup(None);
    let h = rt.os.as_mut().unwrap().new_handle(eonrs_runtime::hle::KObj::Thread { id: 1, entry: 0, arg: 0, stack_top: 0, priority: 0x30 });
    cpu.r = [h, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    rt.hle_svc(0x24, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], eonrs_runtime::hle::RESULT_TIMEOUT);
}

#[test]
fn control_memory_map_mirrors_and_unmap_removes_the_mirror() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    // MEMOP_MAP (4): mirror the heap page at 0x08000000 to 0x0E000000 (a thread stack).
    cpu.r[0..5].copy_from_slice(&[4, 0x0E00_0000, 0x0800_0000, 0x1000, 3]);
    rt.hle_svc(0x01, &mut cpu, &mut mem);
    assert_eq!((cpu.r[0], cpu.r[1]), (0, 0x0E00_0000));
    mem.write_u32(0x0E00_0FF8, 0xCAFE_F00D);
    assert_eq!(mem.read_u32(0x0800_0FF8), 0xCAFE_F00D);
    // Mapping over a used destination fails.
    cpu.r[0..5].copy_from_slice(&[4, 0x0E00_0000, 0x0800_0000, 0x1000, 3]);
    rt.hle_svc(0x01, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], eonrs_runtime::hle::RESULT_INVALID_ADDRESS);
    // MEMOP_UNMAP (5) removes the mirror; the source stays.
    cpu.r[0..5].copy_from_slice(&[5, 0x0E00_0000, 0x0800_0000, 0x1000, 0]);
    rt.hle_svc(0x01, &mut cpu, &mut mem);
    assert_eq!(cpu.r[0], 0);
    assert!(!mem.pages().is_mapped(0x0E00_0000));
    assert_eq!(mem.read_u32(0x0800_0FF8), 0xCAFE_F00D);
}

/// Guest thread body: note the system tick, then block forever on a second event.
fn tick_then_block_thread(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut dyn Rt) {
    rt.hle_svc(0x28, cpu, mem); // GetSystemTick
    mem.write_u32(MARK, cpu.r[0]);
    mem.write_u32(MARK + 4, cpu.r[1]);
    blocked_thread(cpu, mem, rt);
}

#[test]
fn a_sleeping_thread_does_not_move_the_clock_for_the_others() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    rt.dispatch.register(0x0050_0000, tick_then_block_thread);
    let b = create_event(&mut cpu, &mut mem, &mut rt);
    mem.write_u32(EV_SLOT + 0x10, b);
    create_thread(&mut cpu, &mut mem, &mut rt, 0x0050_0000, 0);
    let start = rt.os.as_ref().unwrap().tick;
    // Main sleeps one second.
    cpu.r[0] = 1_000_000_000;
    cpu.r[1] = 0;
    rt.hle_svc(0x0A, &mut cpu, &mut mem);
    let seen = u64::from(mem.read_u32(MARK)) | u64::from(mem.read_u32(MARK + 4)) << 32;
    let end = rt.os.as_ref().unwrap().tick;
    assert!(seen > start && seen - start < 1_000_000, "the other thread ran before the sleep's time passed (saw +{})", seen - start);
    // Then nothing else could run, so time skipped to the deadline.
    assert!(end - start >= 268_000_000, "slept {} ticks", end - start);
}

#[test]
fn local_wireless_answers_as_a_console_with_no_players_nearby() {
    let (mut cpu, mut mem, mut rt) = setup(None);
    let srv = connect_srv(&mut cpu, &mut mem, &mut rt);
    let uds = get_service(&mut cpu, &mut mem, &mut rt, srv, "nwm::UDS");
    // InitializeWithVersion hands out the connection-status event.
    let mut init = vec![0x001B_0302, 0x14000];
    init.extend([0u32; 10]);
    init.extend([0x400, 0, 0]);
    ipc(&mut cpu, &mut mem, &mut rt, uds, &init);
    assert_eq!((reply(&mem, 0), reply(&mem, 1), reply(&mem, 2)), (0x001B_0042, 0, 0));
    assert_ne!(reply(&mem, 3), 0, "event handle");
    // Not connected (status 3).
    ipc(&mut cpu, &mut mem, &mut rt, uds, &[0x000B_0000]);
    assert_eq!((reply(&mem, 0), reply(&mem, 1), reply(&mem, 2)), (0x000B_0340, 0, 3));
    // A scan finds nothing: header max size, size 0xC, no entries.
    let out = 0x0800_0400;
    let mut scan = vec![0x000F_0404, 0x100];
    scan.extend([0u32; 13]);
    scan.extend([0, 0, 0, 0, (0x100 << 4) | 0xC, out]);
    ipc(&mut cpu, &mut mem, &mut rt, uds, &scan);
    assert_eq!(reply(&mem, 1), 0);
    assert_eq!((mem.read_u32(out), mem.read_u32(out + 4), mem.read_u32(out + 8)), (0x100, 0xC, 0));
    // DestroyNetwork without a network: wrong status. Hosting, then destroying, works.
    ipc(&mut cpu, &mut mem, &mut rt, uds, &[0x0008_0000]);
    assert_eq!(reply(&mem, 1), 0xC8A1_11EA);
    ipc(&mut cpu, &mut mem, &mut rt, uds, &[0x001D_0044, 0, 0, 0x0800_0200, 0, 0]);
    assert_eq!(reply(&mem, 1), 0);
    ipc(&mut cpu, &mut mem, &mut rt, uds, &[0x000B_0000]);
    assert_eq!(reply(&mem, 2), 6, "hosting");
    ipc(&mut cpu, &mut mem, &mut rt, uds, &[0x0008_0000]);
    assert_eq!(reply(&mem, 1), 0);
    ipc(&mut cpu, &mut mem, &mut rt, uds, &[0x0003_0000]);
    assert_eq!(reply(&mem, 1), 0);
}
