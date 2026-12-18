//! IPC (`svcSendSyncRequest`) handling for the services hit during startup.

use super::{CallStatus, KObj, Os, RESULT_INVALID_HANDLE, RESULT_NOT_FOUND};
use crate::ro::{self, CroHelper};
use crate::{CpuState, GuestMemory, RuntimeCtx};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Archive {
    RomFs,
    SaveData,
    /// Extra data (archive 6), once created with `CreateExtSaveData`.
    ExtSaveData,
    Sdmc,
    Other(u32),
}

#[derive(Debug, Clone)]
pub enum Session {
    /// A session to a named service (or port).
    Service(String),
    /// An open file. RomFS files read from the level-3 image starting at `base`.
    File { archive: Archive, path: String, base: u64 },
    Directory { path: String, entries: Vec<[u8; DIRECTORY_ENTRY_SIZE]>, cursor: usize },
}

impl Session {
    pub fn label(&self) -> String {
        match self {
            Session::Service(n) => n.clone(),
            Session::File { path, .. } => format!("file {path}"),
            Session::Directory { path, .. } => format!("dir {path}"),
        }
    }
}

const RESULT_NOT_FORMATTED: u32 = 0xC8A0_4554;
/// Store-key prefix of extdata files (see [`Os::store_key`]).
const EXT_PREFIX: &str = "ext:";
const DIRECTORY_ENTRY_SIZE: usize = 0x228;

fn directory_entry(name: &str, directory: bool, size: u64) -> [u8; DIRECTORY_ENTRY_SIZE] {
    let mut entry = [0; DIRECTORY_ENTRY_SIZE];
    for (bytes, unit) in entry[..0x20A].chunks_exact_mut(2).zip(name.encode_utf16()) {
        bytes.copy_from_slice(&unit.to_le_bytes());
    }
    entry[0x21A] = 1;
    entry[0x21C] = if directory { 1 } else { 4 };
    entry[0x220..].copy_from_slice(&size.to_le_bytes());
    entry
}

struct Ipc {
    buf: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_save_secure_value_replies_with_full_ipc_shape() {
        let mut os = Os::new(&Default::default(), &[]);
        let mut mem = GuestMemory::new_paged();
        let ipc = Ipc { buf: 0x1000 };
        mem.pages().map_new(ipc.buf, 0x1000);
        let mut rt = RuntimeCtx::default();
        let mut note = String::new();
        for word in 2..=5 {
            ipc.w(&mut mem, word, u32::MAX);
        }
        ipc.w(&mut mem, 1, 0x1000);
        os.service_call("fs:USER", 0x086F, &ipc, &mut mem, &mut rt, &mut note);
        assert_eq!(ipc.r(&mem, 0), 0x086F_0140);
        assert!((1..=5).all(|word| ipc.r(&mem, word) == 0));

        ipc.w(&mut mem, 1, 0x1000);
        ipc.w(&mut mem, 2, 0x89AB_CDEF);
        ipc.w(&mut mem, 3, 0x0123_4567);
        os.service_call("fs:USER", 0x086E, &ipc, &mut mem, &mut rt, &mut note);
        assert_eq!(ipc.r(&mem, 0), 0x086E_0040);
        ipc.w(&mut mem, 1, 0x1000);
        os.service_call("fs:USER", 0x086F, &ipc, &mut mem, &mut rt, &mut note);
        let words: Vec<_> = (0..=5).map(|word| ipc.r(&mem, word)).collect();
        assert_eq!(words, [0x086F_0140, 0, 1, 0, 0x89AB_CDEF, 0x0123_4567]);
    }

    #[test]
    fn extdata_root_lists_guest_created_directory_once() {
        let mut os = Os::new(&Default::default(), &[]);
        let mut mem = GuestMemory::new_paged();
        let mut cpu = CpuState::default();
        let mut rt = RuntimeCtx::default();
        cpu.tpidruro = 0x1000;
        let ipc = Ipc { buf: cpu.tpidruro + 0x80 };
        mem.pages().map_new(0x1000, 0x1000);
        let fs = os.new_handle(KObj::Session(Session::Service("fs:USER".into())));
        mem.write_bytes(0x1200, b"/\0d\0i\0r\0\0\0");
        ipc.reply(&mut mem, 0x0809, &[0, 6, 0x4152_4348, 4, 10, 0], &[0x2802, 0x1200]);
        assert_eq!(os.send_sync_request_inner(fs, &mut cpu, &mut mem, &mut rt), 0);
        mem.write_bytes(0x1200, b"/\0\0\0");
        ipc.reply(&mut mem, 0x080B, &[6, 0x4152_4348, 4, 4], &[0x1002, 0x1200]);
        assert_eq!(os.send_sync_request_inner(fs, &mut cpu, &mut mem, &mut rt), 0);
        let directory = ipc.r(&mem, 3);
        for expected in [1, 0] {
            ipc.reply(&mut mem, 0x0801, &[1], &[0x228C, 0x1400]);
            assert_eq!(os.send_sync_request_inner(directory, &mut cpu, &mut mem, &mut rt), 0);
            assert_eq!(ipc.r(&mem, 2), expected);
        }
        assert_eq!(mem.read_u16(0x1400), u16::from(b'd'));
        assert_eq!(mem.read_u32(0x1400 + 0x21C), 1);
    }
}

impl Ipc {
    fn r(&self, mem: &GuestMemory, i: u32) -> u32 {
        mem.read_u32(self.buf + 4 * i)
    }
    fn w(&self, mem: &mut GuestMemory, i: u32, v: u32) {
        mem.write_u32(self.buf + 4 * i, v)
    }
    /// Write a response header plus words `[result, rest...]`.
    fn reply(&self, mem: &mut GuestMemory, cmd: u32, normal: &[u32], translate: &[u32]) {
        let hdr = (cmd << 16) | ((normal.len() as u32) << 6) | translate.len() as u32;
        self.w(mem, 0, hdr);
        for (i, &v) in normal.iter().chain(translate).enumerate() {
            self.w(mem, 1 + i as u32, v);
        }
    }
}

/// Handle-copy descriptor for `n` handles.
/// `nwm::UDS` constants (libctru `uds.h`, Azahar `nwm_uds.h` and `result.h`).
mod uds {
    /// NetworkStatus values.
    pub const NOT_CONNECTED: u32 = 3;
    pub const HOST: u32 = 6;
    /// Channel a host network uses when it names none.
    pub const DEFAULT_CHANNEL: u32 = 11;
    /// Size of the RecvBeaconBroadcastData reply header (what an empty scan reports).
    pub const BEACON_REPLY_HEADER: u32 = 0xC;
    /// Result codes: module UDS (68). Wrong status = description 490, summary InvalidState,
    /// level Status; NotInitialized/NotFound as Azahar's GetNodeInformation reports them.
    pub const WRONG_STATUS: u32 = 0xC8A1_11EA;
    pub const NOT_INITIALIZED: u32 = 0xC941_13F8;
    pub const NOT_FOUND: u32 = 0xC901_13FA;
}

/// `nwm::UDS` state for the process.
#[derive(Debug, Clone, Default)]
pub struct Uds {
    pub initialized: bool,
    /// NetworkStatus (0 before Initialize, then 3 not connected or 6 hosting).
    pub status: u32,
    /// Connection-status event handed out by Initialize.
    pub event: Option<u32>,
    pub max_nodes: u8,
}

pub(super) fn copy_handles(n: u32) -> u32 {
    (n - 1) << 26
}
fn move_handles(n: u32) -> u32 {
    0x10 | ((n - 1) << 26)
}

fn read_path(mem: &GuestMemory, ty: u32, ptr: u32, size: u32) -> String {
    match ty {
        // ASCII
        3 => mem.read_cstr(ptr, size as usize),
        // UTF-16
        4 => {
            let mut s = String::new();
            for i in 0..size / 2 {
                let c = mem.read_u16(ptr + 2 * i);
                if c == 0 {
                    break;
                }
                s.push(char::from_u32(u32::from(c)).unwrap_or('?'));
            }
            s
        }
        // Empty / binary
        _ => {
            let words: Vec<String> = (0..size.min(16) / 4).map(|i| format!("{:08X}", mem.read_u32(ptr + 4 * i))).collect();
            if words.is_empty() { String::new() } else { format!("<bin {}>", words.join(" ")) }
        }
    }
}

fn arg_words(mem: &GuestMemory, ipc: &Ipc, hdr: u32) -> Vec<u32> {
    let n = ((hdr >> 6) & 0x3F) + (hdr & 0x3F);
    (0..=n.min(24)).map(|i| ipc.r(mem, i)).collect()
}

fn cmd_name(service: &str, cmd: u32) -> Option<&'static str> {
    let base = service.split(':').next().unwrap_or("").to_ascii_lowercase();
    let base = base.as_str();
    Some(match (base, cmd) {
        ("srv", 0x1) => "RegisterClient",
        ("srv", 0x2) => "EnableNotification",
        ("srv", 0x5) => "GetServiceHandle",
        ("srv", 0x9) => "Subscribe",
        ("srv", 0xA) => "Unsubscribe",
        ("srv", 0xB) => "ReceiveNotification",
        ("srv", 0xC) => "PublishToSubscriber",
        ("fs", 0x0801) => "Initialize",
        ("fs", 0x0861) => "InitializeWithSdkVersion",
        ("fs", 0x0802) => "OpenFile",
        ("fs", 0x0803) => "OpenFileDirectly",
        ("fs", 0x0804) => "DeleteFile",
        ("fs", 0x0808) => "CreateFile",
        ("fs", 0x0809) => "CreateDirectory",
        ("fs", 0x080B) => "OpenDirectory",
        ("fs", 0x080C) => "OpenArchive",
        ("fs", 0x080D) => "ControlArchive",
        ("fs", 0x080E) => "CloseArchive",
        ("fs", 0x0817) => "IsSdmcDetected",
        ("fs", 0x0818) => "IsSdmcWritable",
        ("fs", 0x0845) => "GetFormatInfo",
        ("fs", 0x084C) => "FormatSaveData",
        ("fs", 0x0851) => "CreateExtSaveData",
        ("fs", 0x0852) => "DeleteExtSaveData",
        ("fs", 0x0862) => "SetPriority",
        ("fs", 0x0863) => "GetPriority",
        ("fs", 0x0868) => "InitializeWithSdkVersion",
        ("fs", 0x086E) => "SetThisSaveDataSecureValue",
        ("fs", 0x086F) => "GetThisSaveDataSecureValue",
        ("apt", 0x1) => "GetLockHandle",
        ("apt", 0x2) => "Initialize",
        ("apt", 0x3) => "Enable",
        ("apt", 0x6) => "GetAppletInfo",
        ("apt", 0x9) => "IsRegistered",
        ("apt", 0xB) => "InquireNotification",
        ("apt", 0xD) => "ReceiveParameter",
        ("apt", 0xE) => "GlanceParameter",
        ("apt", 0x43) => "NotifyToWait",
        ("apt", 0x44) => "GetSharedFont",
        ("apt", 0x4B) => "AppletUtility",
        ("apt", 0x4E) => "GetStartupArgument",
        ("apt", 0x4F) => "SetApplicationCpuTimeLimit",
        ("apt", 0x50) => "GetApplicationCpuTimeLimit",
        ("apt", 0x55) => "SetScreenCapPostPermission",
        ("apt", 0x101) => "CheckNew3DSApp",
        ("apt", 0x102) => "CheckNew3DS",
        ("gsp", 0x1) => "WriteHWRegs",
        ("gsp", 0x2) => "WriteHWRegsWithMask",
        ("gsp", 0x4) => "ReadHWRegs",
        ("gsp", 0x5) => "SetBufferSwap",
        ("gsp", 0x8) => "FlushDataCache",
        ("gsp", 0x9) => "InvalidateDataCache",
        ("gsp", 0xB) => "SetLcdForceBlack",
        ("gsp", 0xC) => "TriggerCmdReqQueue",
        ("gsp", 0x10) => "SetAxiConfigQoSMode",
        ("gsp", 0x13) => "RegisterInterruptRelayQueue",
        ("gsp", 0x14) => "UnregisterInterruptRelayQueue",
        ("gsp", 0x16) => "AcquireRight",
        ("gsp", 0x17) => "ReleaseRight",
        ("gsp", 0x18) => "ImportDisplayCaptureInfo",
        ("gsp", 0x1E) => "SetInternalPriorities",
        ("gsp", 0x1F) => "StoreDataCache",
        ("hid", 0xA) => "GetIPCHandles",
        ("hid", 0x11) => "EnableAccelerometer",
        ("hid", 0x12) => "DisableAccelerometer",
        ("hid", 0x13) => "EnableGyroscopeLow",
        ("hid", 0x14) => "DisableGyroscopeLow",
        ("hid", 0x15) => "GetGyroscopeLowRawToDpsCoefficient",
        ("hid", 0x16) => "GetGyroscopeLowCalibrateParam",
        ("hid", 0x17) => "GetSoundVolume",
        ("cfg", 0x1) => "GetConfigInfoBlk2",
        ("cfg", 0x2) => "SecureInfoGetRegion",
        ("cfg", 0x3) => "GenHashConsoleUnique",
        ("cfg", 0x4) => "GetRegionCanadaUSA",
        ("cfg", 0x5) => "GetSystemModel",
        ("cfg", 0x6) => "GetModelNintendo2DS",
        ("cfg", 0x9) => "GetCountryCodeString",
        ("cfg", 0xA) => "GetCountryCodeID",
        ("ptm", 0x1) => "RegisterAlarmClient",
        ("ptm", 0x5) => "GetAdapterState",
        ("ptm", 0x6) => "GetShellState",
        ("ptm", 0x7) => "GetBatteryLevel",
        ("ptm", 0x8) => "GetBatteryChargeState",
        ("ptm", 0x9) => "GetPedometerState",
        ("ptm", 0xB) => "GetStepHistory",
        ("ptm", 0xC) => "GetTotalStepCount",
        ("ndm", 0x1) => "EnterExclusiveState",
        ("ndm", 0x2) => "LeaveExclusiveState",
        ("ndm", 0x3) => "QueryExclusiveMode",
        ("ndm", 0x6) => "SuspendDaemons",
        ("ndm", 0x7) => "ResumeDaemons",
        ("ndm", 0x8) => "SuspendScheduler",
        ("ndm", 0x9) => "ResumeScheduler",
        ("ndm", 0x14) => "OverrideDefaultDaemons",
        ("ndm", 0x15) => "ResetDefaultDaemons",
        ("ndm", 0x16) => "GetDefaultDaemons",
        ("ldr", 0x1) => "Initialize",
        ("ldr", 0x2) => "LoadCRR",
        ("ldr", 0x3) => "UnloadCRR",
        ("ldr", 0x4) => "LoadCRO",
        ("ldr", 0x5) => "UnloadCRO",
        ("ldr", 0x6) => "LinkCRO",
        ("ldr", 0x7) => "UnlinkCRO",
        ("ldr", 0x8) => "Shutdown",
        ("ldr", 0x9) => "LoadCRO_New",
        ("dsp", 0x01) => "RecvData",
        ("dsp", 0x02) => "RecvDataIsReady",
        ("dsp", 0x03) => "SendData",
        ("dsp", 0x04) => "SendDataIsEmpty",
        ("dsp", 0x07) => "SetSemaphore",
        ("dsp", 0x0C) => "ConvertProcessAddressFromDspDram",
        ("dsp", 0x0D) => "WriteProcessPipe",
        ("dsp", 0x0E) => "ReadPipe",
        ("dsp", 0x0F) => "GetPipeReadableSize",
        ("dsp", 0x10) => "ReadPipeIfPossible",
        ("dsp", 0x11) => "LoadComponent",
        ("dsp", 0x12) => "UnloadComponent",
        ("dsp", 0x13) => "FlushDataCache",
        ("dsp", 0x14) => "InvalidateDataCache",
        ("dsp", 0x15) => "RegisterInterruptEvents",
        ("dsp", 0x16) => "GetSemaphoreEventHandle",
        ("dsp", 0x17) => "SetSemaphoreMask",
        ("dsp", 0x1F) => "GetHeadphoneStatus",
        ("dsp", 0x20) => "ForceHeadphoneOut",
        ("dsp", 0x21) => "GetIsDspOccupied",
        ("nwm", 0x01) => "Initialize",
        ("nwm", 0x03) => "Shutdown",
        ("nwm", 0x07) => "UpdateNetworkAttribute",
        ("nwm", 0x08) => "DestroyNetwork",
        ("nwm", 0x0A) => "DisconnectNetwork",
        ("nwm", 0x0B) => "GetConnectionStatus",
        ("nwm", 0x0D) => "GetNodeInformation",
        ("nwm", 0x0F) => "RecvBeaconBroadcastData",
        ("nwm", 0x10) => "SetApplicationData",
        ("nwm", 0x1A) => "GetChannel",
        ("nwm", 0x1B) => "InitializeWithVersion",
        ("nwm", 0x1D) => "BeginHostingNetwork",
        ("nwm", 0x21) => "SetProbeResponseParam",
        ("nwm", 0x22) => "ScanOnConnection",
        ("frd", 0x0001) => "HasLoggedIn",
        ("frd", 0x0002) => "IsOnline",
        ("frd", 0x0005) => "GetMyFriendKey",
        ("frd", 0x0006) => "GetMyPreference",
        ("frd", 0x0007) => "GetMyProfile",
        ("frd", 0x0008) => "GetMyPresence",
        ("frd", 0x0009) => "GetMyScreenName",
        ("frd", 0x000A) => "GetMyMii",
        ("frd", 0x0011) => "GetFriendKeyList",
        ("frd", 0x0017) => "GetFriendAttributeFlags",
        ("frd", 0x0032) => "SetClientSdkVersion",
        ("boss", 0x0001) => "InitializeSession",
        ("boss", 0x0002) => "SetStorageInfo",
        ("boss", 0x0003) => "UnregisterStorage",
        ("boss", 0x0004) => "GetStorageInfo",
        ("boss", 0x0007) => "GetNewArrivalFlag",
        ("boss", 0x0008) => "RegisterNewArrivalEvent",
        ("boss", 0x0009) => "SetOptoutFlag",
        ("boss", 0x000A) => "GetOptoutFlag",
        ("boss", 0x002F) => "RegisterStorageEntry",
        ("boss", 0x0030) => "GetStorageEntryInfo",
        // y2r:u (3dbrew Camera_Services#y2r:u)
        ("y2r", 0x01) => "SetInputFormat",
        ("y2r", 0x02) => "GetInputFormat",
        ("y2r", 0x03) => "SetOutputFormat",
        ("y2r", 0x04) => "GetOutputFormat",
        ("y2r", 0x05) => "SetRotation",
        ("y2r", 0x06) => "GetRotation",
        ("y2r", 0x07) => "SetBlockAlignment",
        ("y2r", 0x08) => "GetBlockAlignment",
        ("y2r", 0x09) => "SetSpacialDithering",
        ("y2r", 0x0A) => "GetSpacialDithering",
        ("y2r", 0x0B) => "SetTemporalDithering",
        ("y2r", 0x0C) => "GetTemporalDithering",
        ("y2r", 0x0D) => "SetTransferEndInterrupt",
        ("y2r", 0x0E) => "GetTransferEndInterrupt",
        ("y2r", 0x0F) => "GetTransferEndEvent",
        ("y2r", 0x10) => "SetSendingY",
        ("y2r", 0x11) => "SetSendingU",
        ("y2r", 0x12) => "SetSendingV",
        ("y2r", 0x13) => "SetSendingYuv",
        ("y2r", 0x14) => "IsFinishedSendingYuv",
        ("y2r", 0x15) => "IsFinishedSendingY",
        ("y2r", 0x16) => "IsFinishedSendingU",
        ("y2r", 0x17) => "IsFinishedSendingV",
        ("y2r", 0x18) => "SetReceiving",
        ("y2r", 0x19) => "IsFinishedReceiving",
        ("y2r", 0x1A) => "SetInputLineWidth",
        ("y2r", 0x1B) => "GetInputLineWidth",
        ("y2r", 0x1C) => "SetInputLines",
        ("y2r", 0x1D) => "GetInputLines",
        ("y2r", 0x1E) => "SetCoefficientParams",
        ("y2r", 0x1F) => "GetCoefficientParams",
        ("y2r", 0x20) => "SetStandardCoefficient",
        ("y2r", 0x21) => "GetStandardCoefficientParams",
        ("y2r", 0x22) => "SetAlpha",
        ("y2r", 0x23) => "GetAlpha",
        ("y2r", 0x24) => "SetDitheringWeightParams",
        ("y2r", 0x25) => "GetDitheringWeightParams",
        ("y2r", 0x26) => "StartConversion",
        ("y2r", 0x27) => "StopConversion",
        ("y2r", 0x28) => "IsBusyConversion",
        ("y2r", 0x29) => "SetPackageParameter",
        ("y2r", 0x2A) => "PingProcess",
        ("y2r", 0x2B) => "DriverInitialize",
        ("y2r", 0x2C) => "DriverFinalize",
        ("y2r", 0x2D) => "GetPackageParameter",
        _ => return None,
    })
}

fn file_cmd_name(cmd: u32) -> Option<&'static str> {
    Some(match cmd {
        0x0801 => "OpenSubFile",
        0x0802 => "Read",
        0x0803 => "Write",
        0x0804 => "GetSize",
        0x0805 => "SetSize",
        0x0806 => "GetAttributes",
        0x0807 => "SetAttributes",
        0x0808 => "Close",
        0x0809 => "Flush",
        0x080A => "SetPriority",
        0x080B => "GetPriority",
        0x080C => "OpenLinkFile",
        _ => return None,
    })
}

impl Os {
    pub(super) fn send_sync_request(&mut self, handle: u32, cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx) -> u32 {
        let Some(t) = super::profile::start() else { return self.send_sync_request_inner(handle, cpu, mem, rt) };
        let cmd = Ipc { buf: cpu.tpidruro + 0x80 }.r(mem, 0) >> 16;
        let label = match self.handles.get(&handle) {
            Some(KObj::Session(Session::Service(n))) => n.clone(),
            Some(KObj::Session(Session::File { .. })) => "file".into(),
            _ => "other".into(),
        };
        let r = self.send_sync_request_inner(handle, cpu, mem, rt);
        super::profile::add_ipc(format!("{label}:0x{cmd:04X}"), t.elapsed());
        r
    }

    fn send_sync_request_inner(&mut self, handle: u32, cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx) -> u32 {
        let ipc = Ipc { buf: cpu.tpidruro + 0x80 };
        let hdr = ipc.r(mem, 0);
        let cmd = hdr >> 16;
        let args = arg_words(mem, &ipc, hdr);
        let caller = rt.last_entered;
        let session = match self.handles.get(&handle) {
            Some(KObj::Session(s)) => s.clone(),
            other => {
                let note = format!("handle 0x{handle:X} is {other:?}");
                self.record("ipc", format!("<bad handle>::0x{cmd:04X}"), args, CallStatus::Unimplemented, RESULT_INVALID_HANDLE, caller, note);
                return RESULT_INVALID_HANDLE;
            }
        };
        let (label, known) = match &session {
            Session::Service(n) => (n.clone(), cmd_name(n, cmd)),
            Session::File { .. } => ("file".to_string(), file_cmd_name(cmd)),
            Session::Directory { .. } => ("dir".to_string(), match cmd {
                0x0801 => Some("Read"),
                0x0802 => Some("Close"),
                _ => None,
            }),
        };
        let mut note = String::new();
        let status = match &session {
            Session::Service(name) => self.service_call(name, cmd, &ipc, mem, rt, &mut note),
            Session::File { archive, path, base } => self.file_call(handle, archive.clone(), path, *base, cmd, &ipc, mem, &mut note),
            Session::Directory { entries, cursor, .. } => match cmd {
                0x0801 => {
                    let descriptor = ipc.r(mem, 2);
                    let address = ipc.r(mem, 3);
                    let capacity = (descriptor >> 4) as usize / DIRECTORY_ENTRY_SIZE;
                    let count = (ipc.r(mem, 1) as usize).min(capacity).min(entries.len() - cursor);
                    for (i, entry) in entries[*cursor..*cursor + count].iter().enumerate() {
                        mem.write_bytes(address + (i * DIRECTORY_ENTRY_SIZE) as u32, entry);
                    }
                    if let Some(KObj::Session(Session::Directory { cursor, .. })) = self.handles.get_mut(&handle) {
                        *cursor += count;
                    }
                    note = format!("{}: returned {count} directory entries", session.label());
                    ipc.reply(mem, cmd, &[0, count as u32], &[descriptor, address]);
                    CallStatus::Handled
                }
                0x0802 => {
                    self.handles.remove(&handle);
                    ipc.reply(mem, cmd, &[0], &[]);
                    CallStatus::Handled
                }
                _ => CallStatus::Unimplemented,
            },
        };
        let status = if known.is_none() && status == CallStatus::Handled { CallStatus::Unimplemented } else { status };
        if status == CallStatus::Unimplemented && known.is_none() {
            // Unknown command: answer success with zeroed outputs.
            ipc.reply(mem, cmd, &[0], &[]);
        }
        let name = format!("{label}::{}", known.map_or(format!("0x{cmd:04X}"), str::to_string));
        let result = ipc.r(mem, 1);
        if !note.is_empty() || matches!(session, Session::File { .. }) {
            if note.is_empty() {
                note = session.label();
            }
        }
        let note = format!("h=0x{handle:X} {note}");
        self.record("ipc", name, args, status, result, caller, note);
        0
    }

    fn open_file(&mut self, mem: &mut GuestMemory, archive: Archive, path: String, flags: u32, note: &mut String) -> Result<u32, u32> {
        *note = format!("{archive:?}:{path} flags {flags}");
        match archive {
            Archive::RomFs => {
                // Archive 3 with an empty/binary path is the RomFS level-3 image itself.
                if self.romfs.is_empty() {
                    return Err(RESULT_NOT_FOUND);
                }
                Ok(self.new_handle(KObj::Session(Session::File { archive, path, base: 0 })))
            }
            Archive::SaveData | Archive::ExtSaveData => {
                if archive == Archive::SaveData && !self.save_formatted {
                    return Err(RESULT_NOT_FORMATTED);
                }
                if archive == Archive::ExtSaveData && !self.ext_save_created {
                    return Err(RESULT_NOT_FOUND);
                }
                let path = Os::store_key(&archive, &path);
                if !self.save.contains_key(&path) {
                    if flags & 4 == 0 {
                        return Err(RESULT_NOT_FOUND);
                    }
                    self.save.insert(path.clone(), Vec::new());
                }
                let _ = mem;
                Ok(self.new_handle(KObj::Session(Session::File { archive, path, base: 0 })))
            }
            _ => Err(RESULT_NOT_FOUND),
        }
    }

    /// Key of a file in the in-memory save store: save data paths as-is, extdata paths
    /// prefixed so formatting the save archive leaves them alone.
    fn store_key(archive: &Archive, path: &str) -> String {
        match archive {
            Archive::ExtSaveData => format!("{EXT_PREFIX}{path}"),
            _ => path.to_string(),
        }
    }

    fn archive_kind(id: u32) -> Archive {
        match id {
            3 => Archive::RomFs,
            4 => Archive::SaveData,
            6 => Archive::ExtSaveData,
            9 => Archive::Sdmc,
            o => Archive::Other(o),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn file_call(&mut self, handle: u32, archive: Archive, path: &str, base: u64, cmd: u32, ipc: &Ipc, mem: &mut GuestMemory, note: &mut String) -> CallStatus {
        let size = |os: &Os| -> u64 {
            match archive {
                Archive::RomFs => os.romfs.len(),
                _ => os.save.get(path).map_or(0, |v| v.len() as u64),
            }
        };
        match cmd {
            0x0802 => {
                let off = u64::from(ipc.r(mem, 1)) | (u64::from(ipc.r(mem, 2)) << 32);
                let len = ipc.r(mem, 3);
                let ptr = ipc.r(mem, 5);
                let total = size(self);
                let n = (total.saturating_sub(off)).min(u64::from(len)) as usize;
                let start = (base + off) as usize;
                let data: Vec<u8> = match archive {
                    Archive::RomFs => match self.romfs.read(start as u64, n) {
                        Ok(d) => d,
                        Err(e) => {
                            *note = format!("{path} @0x{off:X}: RomFS read failed: {e}");
                            ipc.reply(mem, cmd, &[RESULT_NOT_FOUND, 0], &[]);
                            return CallStatus::Handled;
                        }
                    },
                    _ => self.save.get(path).map(|v| v[start..start + n].to_vec()).unwrap_or_default(),
                };
                mem.write_bytes(ptr, &data);
                *note = format!("{path} @0x{off:X} len 0x{len:X} -> 0x{n:X}");
                if n > 0 && matches!(archive, Archive::RomFs) {
                    if let Some(file) = self.romfs.overlay_file_at(start as u64) {
                        note.push_str(&format!(" [overlay: {}]", file.display()));
                    }
                }
                ipc.reply(mem, cmd, &[0, n as u32], &[ipc.r(mem, 4), ptr]);
                CallStatus::Handled
            }
            0x0803 => {
                let off = (u64::from(ipc.r(mem, 1)) | (u64::from(ipc.r(mem, 2)) << 32)) as usize;
                let len = ipc.r(mem, 3);
                let ptr = ipc.r(mem, 6);
                let mut buf = vec![0u8; len as usize];
                mem.read_bytes(ptr, &mut buf);
                if matches!(archive, Archive::SaveData | Archive::ExtSaveData) {
                    let f = self.save.entry(path.to_string()).or_default();
                    if f.len() < off + buf.len() {
                        f.resize(off + buf.len(), 0);
                    }
                    f[off..off + buf.len()].copy_from_slice(&buf);
                }
                ipc.reply(mem, cmd, &[0, len], &[ipc.r(mem, 5), ptr]);
                CallStatus::Handled
            }
            0x0804 => {
                let s = size(self);
                ipc.reply(mem, cmd, &[0, s as u32, (s >> 32) as u32], &[]);
                CallStatus::Handled
            }
            0x0805 => {
                let n = ipc.r(mem, 1) as usize;
                if let Some(f) = self.save.get_mut(path) {
                    f.resize(n, 0);
                }
                ipc.reply(mem, cmd, &[0], &[]);
                CallStatus::Handled
            }
            0x0808 => {
                self.handles.remove(&handle);
                ipc.reply(mem, cmd, &[0], &[]);
                CallStatus::Handled
            }
            0x0809 | 0x080A => {
                ipc.reply(mem, cmd, &[0], &[]);
                CallStatus::Handled
            }
            0x080B => {
                ipc.reply(mem, cmd, &[0, 0], &[]);
                CallStatus::Handled
            }
            0x080C => {
                let h = self.new_handle(KObj::Session(Session::File { archive, path: path.to_string(), base }));
                ipc.reply(mem, cmd, &[0], &[move_handles(1), h]);
                CallStatus::Handled
            }
            _ => CallStatus::Unimplemented,
        }
    }

    fn service_call(&mut self, name: &str, cmd: u32, ipc: &Ipc, mem: &mut GuestMemory, rt: &mut RuntimeCtx, note: &mut String) -> CallStatus {
        let base = name.split(':').next().unwrap_or("").to_ascii_lowercase();
        let ok = |mem: &mut GuestMemory, extra: &[u32]| {
            let mut v = vec![0];
            v.extend_from_slice(extra);
            ipc.reply(mem, cmd, &v, &[]);
        };
        match (base.as_str(), cmd) {
            // ---- srv: -------------------------------------------------------------
            ("srv", 0x1 | 0x9 | 0xA | 0xC) => {
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("srv", 0x2) => {
                let h = self.new_handle(KObj::Semaphore { count: 0, max: 64 });
                ipc.reply(mem, cmd, &[0], &[copy_handles(1), h]);
                CallStatus::Handled
            }
            ("srv", 0x5) => {
                let mut raw = [0u8; 8];
                for i in 0..2 {
                    raw[4 * i..4 * i + 4].copy_from_slice(&ipc.r(mem, 1 + i as u32).to_le_bytes());
                }
                let len = (ipc.r(mem, 3) as usize).min(8);
                let svc = String::from_utf8_lossy(&raw[..len]).trim_end_matches('\0').to_string();
                *note = svc.clone();
                let h = self.new_handle(KObj::Session(Session::Service(svc)));
                ipc.reply(mem, cmd, &[0], &[move_handles(1), h]);
                CallStatus::Handled
            }
            ("srv", 0xB) => {
                ok(mem, &[0]);
                CallStatus::Handled
            }

            // ---- fs:USER -------------------------------------------------------------
            ("fs", 0x0801 | 0x0861 | 0x0868 | 0x0862 | 0x080E | 0x080D) => {
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("fs", 0x0863) => {
                ok(mem, &[0]);
                CallStatus::Handled
            }
            ("fs", 0x086E) => {
                let slot = ipc.r(mem, 1);
                let value = u64::from(ipc.r(mem, 2)) | (u64::from(ipc.r(mem, 3)) << 32);
                self.save_secure_values.insert(slot, value);
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("fs", 0x086F) => {
                let slot = ipc.r(mem, 1);
                let secure = self.save_secure_values.get(&slot).copied();
                let value = secure.unwrap_or_default();
                // Native profiles represent a virtual SD title, so gamecard is false.
                ok(mem, &[u32::from(secure.is_some()), 0, value as u32, (value >> 32) as u32]);
                CallStatus::Handled
            }
            ("fs", 0x0817 | 0x0818) => {
                ok(mem, &[0]);
                CallStatus::Handled
            }
            ("fs", 0x080C) => {
                let id = ipc.r(mem, 1);
                let kind = Os::archive_kind(id);
                let path = read_path(mem, ipc.r(mem, 2), ipc.r(mem, 5), ipc.r(mem, 3));
                *note = format!("archive 0x{id:X} {path}");
                match kind {
                    Archive::SaveData if !self.save_formatted => {
                        ok(mem, &[]);
                        ipc.w(mem, 1, RESULT_NOT_FORMATTED);
                    }
                    Archive::ExtSaveData if !self.ext_save_created => {
                        ok(mem, &[]);
                        ipc.w(mem, 1, RESULT_NOT_FOUND);
                    }
                    Archive::RomFs | Archive::SaveData | Archive::ExtSaveData | Archive::Sdmc => {
                        // Archive handle = archive id in the low word.
                        ok(mem, &[id, 0x4152_4348]);
                    }
                    Archive::Other(_) => {
                        ok(mem, &[]);
                        ipc.w(mem, 1, RESULT_NOT_FOUND);
                        return CallStatus::Stubbed;
                    }
                }
                CallStatus::Handled
            }
            ("fs", 0x0802) => {
                let arch = ipc.r(mem, 2);
                let path = read_path(mem, ipc.r(mem, 4), ipc.r(mem, 9), ipc.r(mem, 5));
                let flags = ipc.r(mem, 6);
                match self.open_file(mem, Os::archive_kind(arch), path, flags, note) {
                    Ok(h) => ipc.reply(mem, cmd, &[0], &[move_handles(1), h]),
                    Err(e) => ipc.reply(mem, cmd, &[e], &[move_handles(1), 0]),
                }
                CallStatus::Handled
            }
            ("fs", 0x0803) => {
                let arch = ipc.r(mem, 2);
                let apath = read_path(mem, ipc.r(mem, 3), ipc.r(mem, 10), ipc.r(mem, 4));
                let fpath = read_path(mem, ipc.r(mem, 5), ipc.r(mem, 12), ipc.r(mem, 6));
                let flags = ipc.r(mem, 7);
                let r = self.open_file(mem, Os::archive_kind(arch), format!("{apath}{fpath}"), flags, note);
                match r {
                    Ok(h) => ipc.reply(mem, cmd, &[0], &[move_handles(1), h]),
                    Err(e) => ipc.reply(mem, cmd, &[e], &[move_handles(1), 0]),
                }
                CallStatus::Handled
            }
            ("fs", 0x0808) => {
                let path = read_path(mem, ipc.r(mem, 4), ipc.r(mem, 10), ipc.r(mem, 5));
                let size = ipc.r(mem, 7) as usize;
                *note = path.clone();
                self.save.insert(Os::store_key(&Os::archive_kind(ipc.r(mem, 2)), &path), vec![0; size]);
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("fs", 0x0804) => {
                let path = read_path(mem, ipc.r(mem, 4), ipc.r(mem, 7), ipc.r(mem, 5));
                *note = path.clone();
                self.save.remove(&Os::store_key(&Os::archive_kind(ipc.r(mem, 2)), &path));
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("fs", 0x0809) => {
                let archive = Os::archive_kind(ipc.r(mem, 2));
                let path = read_path(mem, ipc.r(mem, 4), ipc.r(mem, 8), ipc.r(mem, 5));
                *note = path.clone();
                if matches!(archive, Archive::SaveData | Archive::ExtSaveData) {
                    self.save_directories.insert(Os::store_key(&archive, path.trim_end_matches('/')));
                }
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("fs", 0x080B) => {
                let path = read_path(mem, ipc.r(mem, 3), ipc.r(mem, 6), ipc.r(mem, 4));
                *note = path.clone();
                let archive = Os::archive_kind(ipc.r(mem, 1));
                let mut entries = Vec::new();
                if matches!(archive, Archive::SaveData | Archive::ExtSaveData) {
                    let prefix = Os::store_key(&archive, &format!("{}/", path.trim_end_matches('/')));
                    let child = |key: &str| key.strip_prefix(&prefix).filter(|name| !name.is_empty() && !name.contains('/')).map(str::to_owned);
                    entries.extend(self.save_directories.iter().filter_map(|key| child(key))
                        .map(|name| directory_entry(&name, true, 0)));
                    entries.extend(self.save.iter().filter_map(|(key, bytes)| child(key)
                        .map(|name| directory_entry(&name, false, bytes.len() as u64))));
                }
                let h = self.new_handle(KObj::Session(Session::Directory { path, entries, cursor: 0 }));
                ipc.reply(mem, cmd, &[0], &[move_handles(1), h]);
                CallStatus::Handled
            }
            ("fs", 0x0851) => {
                // CreateExtSaveData(info: u8 media, pad, u64 save id, u32 unknown; directories,
                // files, u64 size limit, icon size; icon buffer). One in-memory extdata per title.
                let (media, id_lo, id_hi) = (ipc.r(mem, 1) & 0xFF, ipc.r(mem, 2), ipc.r(mem, 3));
                let (dirs, files) = (ipc.r(mem, 5), ipc.r(mem, 6));
                *note = format!("media {media} id 0x{id_hi:08X}{id_lo:08X} {dirs} directories {files} files");
                self.ext_save_created = true;
                self.ext_format = [0, dirs, files, 0];
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("fs", 0x0852) => {
                // DeleteExtSaveData
                self.ext_save_created = false;
                self.save.retain(|k, _| !k.starts_with(EXT_PREFIX));
                self.save_directories.retain(|k| !k.starts_with(EXT_PREFIX));
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("fs", 0x0845) => {
                // GetFormatInfo(archive id, path) -> total size, directories, files, duplicate
                // data: what the archive was formatted / created with.
                let id = ipc.r(mem, 1);
                match Os::archive_kind(id) {
                    Archive::ExtSaveData if self.ext_save_created => ok(mem, &self.ext_format),
                    Archive::ExtSaveData => {
                        ok(mem, &[0; 4]);
                        ipc.w(mem, 1, RESULT_NOT_FOUND);
                    }
                    _ if self.save_formatted => ok(mem, &self.save_format),
                    _ => {
                        ok(mem, &[0; 4]);
                        ipc.w(mem, 1, RESULT_NOT_FORMATTED);
                    }
                }
                *note = format!("archive 0x{id:X}");
                CallStatus::Handled
            }
            ("fs", 0x084C) => {
                // FormatSaveData(archive, path, block size, directories, files, directory
                // buckets, file buckets, duplicate data). Azahar reports a total size of
                // block size x 512.
                let (blocks, dirs, files, dup) = (ipc.r(mem, 4), ipc.r(mem, 5), ipc.r(mem, 6), ipc.r(mem, 9) & 0xFF);
                self.save_format = [blocks.wrapping_mul(512), dirs, files, dup];
                self.save_formatted = true;
                self.save.retain(|k, _| k.starts_with(EXT_PREFIX));
                self.save_directories.retain(|k| k.starts_with(EXT_PREFIX));
                ok(mem, &[]);
                CallStatus::Handled
            }

            // ---- apt -------------------------------------------------------------------
            ("apt", 0x1) => {
                let h = self.new_handle(KObj::Mutex { locked: false });
                ipc.reply(mem, cmd, &[0, 0, 0], &[copy_handles(1), h]);
                CallStatus::Handled
            }
            ("apt", 0x2) => {
                let notify = self.new_handle(KObj::Event { signaled: false, oneshot: true, name: "apt notification".into() });
                let resume = self.new_handle(KObj::Event { signaled: true, oneshot: true, name: "apt parameter".into() });
                ipc.reply(mem, cmd, &[0], &[copy_handles(2), notify, resume]);
                CallStatus::Handled
            }
            ("apt", 0x3 | 0x43 | 0x4F | 0x55) => {
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("apt", 0x9) => {
                ok(mem, &[1]);
                CallStatus::Handled
            }
            ("apt", 0xB) => {
                ok(mem, &[0]);
                CallStatus::Handled
            }
            ("apt", 0xD | 0xE) => {
                // First parameter an application sees: Wakeup from the system (no buffer).
                ipc.reply(mem, cmd, &[0, 0, 1, 0], &[copy_handles(1), 0, 2, ipc.r(mem, 0x41)]);
                CallStatus::Handled
            }
            ("apt", 0x44) => {
                // NS has loaded the system font into a memory block (0x80-byte header, then
                // the CFNT). On the first request it rewrites the font's internal offsets
                // into addresses for where the block is mapped and marks it CFNU; every
                // request returns that address and a handle to the block.
                use eonrs_loader::sysfont;
                const SHARED_FONT_ADDR: u32 = 0x1800_0000;
                let size = sysfont::SHARED_FONT_BLOCK_SIZE as u32;
                let h = match self.shared_font_handle {
                    Some(h) => {
                        *note = "font already relocated".into();
                        h
                    }
                    None => {
                        let backing = self.alloc_backing(mem, size);
                        // The kernel exposes the font at its fixed address whatever address
                        // the title later passes to svcMapMemoryBlock.
                        mem.pages().alias(SHARED_FONT_ADDR, backing, size);
                        let font_addr = SHARED_FONT_ADDR + sysfont::SHARED_FONT_FONT_OFFSET as u32;
                        match self.shared_font.as_mut().map(|b| sysfont::relocate_shared_font(b, font_addr).map(|_| b)) {
                            Some(Ok(block)) => {
                                mem.write_bytes(SHARED_FONT_ADDR, block);
                                *note = format!("system font relocated to 0x{font_addr:08X}");
                            }
                            other => {
                                // No font: status 2 (loaded) so the title stops waiting.
                                mem.write_u32(SHARED_FONT_ADDR, sysfont::SHARED_FONT_STATUS_LOADED);
                                *note = match other {
                                    Some(Err(e)) => format!("system font rejected ({e}); empty block"),
                                    _ => "no system font configured; empty block".into(),
                                };
                            }
                        }
                        let h = self.new_handle(KObj::MemBlock { backing, size, addr: SHARED_FONT_ADDR });
                        self.shared_font_handle = Some(h);
                        h
                    }
                };
                ipc.reply(mem, cmd, &[0, SHARED_FONT_ADDR], &[copy_handles(1), h]);
                if self.shared_font.is_some() {
                    CallStatus::Handled
                } else {
                    CallStatus::Stubbed
                }
            }
            ("apt", 0x4E) => {
                ok(mem, &[0]);
                CallStatus::Stubbed
            }
            ("apt", 0x50) => {
                ok(mem, &[80]);
                CallStatus::Handled
            }
            ("apt", 0x101 | 0x102) => {
                ok(mem, &[0]);
                CallStatus::Handled
            }
            ("apt", 0x4B) => {
                ok(mem, &[0]);
                CallStatus::Stubbed
            }

            // ---- gsp::Gpu (registered but no GPU work yet) --------------------------------
            ("gsp", 0x13) => {
                let event = ipc.r(mem, 3);
                if let Some(KObj::Event { name, .. }) = self.handles.get_mut(&event) {
                    *name = "gsp interrupt".into();
                }
                let shmem = self.alloc_backing(mem, 0x1000);
                self.gsp = Some((event, shmem));
                let block = self.new_handle(KObj::MemBlock { backing: shmem, size: 0x1000, addr: 0 });
                // 0x2A07: "first initialisation" success code, thread index 0.
                ipc.reply(mem, cmd, &[0x2A07, 0], &[copy_handles(1), block]);
                CallStatus::Handled
            }
            ("gsp", 0x4) => {
                let size = ipc.r(mem, 2);
                let ptr = ipc.r(mem, 0x41);
                mem.write_bytes(ptr, &vec![0; size.min(0x80) as usize]);
                ipc.reply(mem, cmd, &[0], &[]);
                CallStatus::Stubbed
            }
            ("gsp", 0x16 | 0x17 | 0x14) => {
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("gsp", 0xC) => {
                *note = self.gsp_run_commands(mem);
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("gsp", 0x1 | 0x2) => {
                // WriteHWRegs(offset, size, data) / WriteHWRegsWithMask(offset, size, data, mask).
                let (offset, size, data) = (ipc.r(mem, 1), ipc.r(mem, 2).min(0x80), ipc.r(mem, 4));
                let mask = (cmd == 0x2).then(|| ipc.r(mem, 6));
                let values: Vec<u32> = (0..size / 4)
                    .map(|i| {
                        let v = mem.read_u32(data + 4 * i);
                        match mask {
                            Some(m) => {
                                let m = mem.read_u32(m + 4 * i);
                                let old = self.gpu_regs.get(&(offset + 4 * i)).copied().unwrap_or(0);
                                (old & !m) | (v & m)
                            }
                            None => v,
                        }
                    })
                    .collect();
                self.gsp_write_regs(offset, &values);
                *note = format!("0x{offset:06X} {values:08X?}");
                ok(mem, &[]);
                CallStatus::Stubbed
            }
            ("gsp", 0x5) => {
                let screen = ipc.r(mem, 1);
                let info: Vec<u32> = (2..9).map(|i| ipc.r(mem, i)).collect();
                self.gsp_set_buffer_swap(screen, &info);
                *note = format!("screen {screen} info {info:08X?}");
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("gsp", 0x8 | 0x9 | 0xB | 0x10 | 0x1E | 0x1F | 0x18) => {
                ok(mem, &[]);
                CallStatus::Stubbed
            }

            // ---- hid -------------------------------------------------------------------
            ("hid", 0xA) => {
                let shmem = self.alloc_backing(mem, 0x2B0);
                let block = self.new_handle(KObj::MemBlock { backing: shmem, size: 0x1000, addr: 0 });
                let mut hs = vec![copy_handles(6), block];
                for n in ["pad0", "pad1", "accel", "gyro", "debugpad"] {
                    hs.push(self.new_handle(KObj::Event { signaled: false, oneshot: true, name: format!("hid {n}") }));
                }
                // The HID module updates this block every frame (see `hid.rs`).
                self.hid.shmem = shmem;
                self.hid.pad_events = [hs[2], hs[3]];
                ipc.reply(mem, cmd, &[0], &hs);
                CallStatus::Handled
            }
            ("hid", 0x11..=0x14) => {
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("hid", 0x15) => {
                ok(mem, &[14.375f32.to_bits()]);
                CallStatus::Handled
            }
            ("hid", 0x16) => {
                ok(mem, &[0; 5]);
                CallStatus::Stubbed
            }
            ("hid", 0x17) => {
                ok(mem, &[0x3F]);
                CallStatus::Handled
            }

            // ---- cfg -------------------------------------------------------------------
            ("cfg", 0x1) => {
                let (size, block, ptr) = (ipc.r(mem, 1), ipc.r(mem, 2), ipc.r(mem, 4));
                let mut data = vec![0u8; size as usize];
                let mut status = CallStatus::Handled;
                match block {
                    0x000A_0002 => data[0] = 1, // language: English
                    0x000B_0000 => {
                        if size >= 4 {
                            data[2] = 1; // state/province
                            data[3] = 49; // country: USA
                        }
                    }
                    0x000A_0000 => {
                        for (i, c) in "eonRS".encode_utf16().enumerate() {
                            data[2 * i..2 * i + 2].copy_from_slice(&c.to_le_bytes());
                        }
                    }
                    0x000A_0001 => {
                        if size >= 2 {
                            data[0] = 1;
                            data[1] = 1;
                        }
                    }
                    0x0007_0001 => data[0] = 1, // stereo sound
                    0x0005_0005 => {
                        // Stereo camera settings: eight f32s, meaning undocumented. Values
                        // are the console defaults Azahar ships (cfg_defaults.cpp,
                        // DEFAULT_STEREO_CAMERA_SETTINGS). Zeros make the title's 3D
                        // projection matrices NaN, so every model is clipped away.
                        const STEREO_CAMERA: [f32; 8] = [62.0, 289.0, 76.8, 46.08, 10.0, 5.0, 55.58, 21.57];
                        let bytes: Vec<u8> = STEREO_CAMERA.iter().flat_map(|f| f.to_le_bytes()).collect();
                        let n = data.len().min(bytes.len());
                        data[..n].copy_from_slice(&bytes[..n]);
                    }
                    _ => status = CallStatus::Stubbed,
                }
                *note = format!("block 0x{block:08X} size 0x{size:X}");
                mem.write_bytes(ptr, &data);
                ipc.reply(mem, cmd, &[0], &[ipc.r(mem, 3), ptr]);
                status
            }
            ("cfg", 0x2) => {
                ok(mem, &[1]);
                CallStatus::Handled
            }
            ("cfg", 0x3) => {
                ok(mem, &[0x1234_5678, 0x9ABC]);
                CallStatus::Handled
            }
            ("cfg", 0x4) => {
                ok(mem, &[1]);
                CallStatus::Handled
            }
            ("cfg", 0x5) => {
                ok(mem, &[0]);
                CallStatus::Handled
            }
            ("cfg", 0x6) => {
                ok(mem, &[1]);
                CallStatus::Handled
            }
            ("cfg", 0x9 | 0xA) => {
                ok(mem, &[if cmd == 0x9 { 0x5553 } else { 49 }]);
                CallStatus::Handled
            }

            // ---- ptm -------------------------------------------------------------------
            ("ptm", 0x1) => {
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("ptm", 0x5) => {
                ok(mem, &[1]);
                CallStatus::Handled
            }
            ("ptm", 0x6) => {
                ok(mem, &[1]);
                CallStatus::Handled
            }
            ("ptm", 0x7) => {
                ok(mem, &[5]);
                CallStatus::Handled
            }
            ("ptm", 0x8 | 0x9 | 0xC) => {
                ok(mem, &[0]);
                CallStatus::Handled
            }
            ("ptm", 0xB) => {
                ok(mem, &[]);
                CallStatus::Stubbed
            }

            // ---- ndm -------------------------------------------------------------------
            ("ndm", 0x1 | 0x2 | 0x6 | 0x7 | 0x8 | 0x9 | 0x14 | 0x15) => {
                ok(mem, &[]);
                CallStatus::Handled
            }
            ("ndm", 0x3 | 0x16) => {
                ok(mem, &[0]);
                CallStatus::Handled
            }

            // ---- dsp::DSP --------------------------------------------------------------
            ("dsp", _) => {
                let words: Vec<u32> = (0..=0x41).map(|i| ipc.r(mem, i)).collect();
                let (status, normal, translate) = self.dsp_call(cmd, &words, mem, note);
                ipc.reply(mem, cmd, &normal, &translate);
                status
            }

            // ---- y2r:u -----------------------------------------------------------------
            ("y2r", _) => {
                let words: Vec<u32> = (0..=8).map(|i| ipc.r(mem, i)).collect();
                let (status, normal, translate) = self.y2r_call(cmd, &words, mem, note);
                ipc.reply(mem, cmd, &normal, &translate);
                status
            }

            // ---- ldr:ro ----------------------------------------------------------------
            ("ldr", _) if name == "ldr:ro" => {
                // The RO sysmodule applies relocations to code.bin's import stubs through a
                // writable mapping of the process's code: its writes are not guest writes.
                mem.pages().set_privileged(true);
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.ro_call(cmd, ipc, mem, rt, note)));
                mem.pages().set_privileged(false);
                match r {
                    Ok(s) => s,
                    Err(p) => std::panic::resume_unwind(p),
                }
            }

            // ---- nwm::UDS: local wireless with no players nearby -----------------------------
            ("nwm", _) => self.uds_call(cmd, ipc, mem, note),

            // ---- frd:u / boss:U: offline stubs ---------------------------------------------
            ("frd" | "boss", _) => self.offline_stub(&base, cmd, ipc, mem, note),

            _ => CallStatus::Unimplemented,
        }
    }

    /// `nwm::UDS` as a console with wireless on and no other player in range. Layouts and
    /// result codes follow libctru (`uds.c`, `uds.h`) and Azahar (`nwm_uds.cpp`, `.h`,
    /// `result.h`); no code is taken from either. Provenance:
    /// - https://github.com/devkitPro/libctru/blob/master/libctru/source/services/uds.c
    /// - https://github.com/azahar-emu/azahar/blob/master/src/core/hle/service/nwm/nwm_uds.cpp
    ///
    /// Initialize hands out the connection-status event; scans find no beacons (a reply
    /// header with size 0xC and no entries); hosting works (status 6, node 1, alone);
    /// DestroyNetwork/DisconnectNetwork follow the host/not-host rules; Shutdown ends it.
    /// Data commands (Bind, SendTo, PullPacket...) stay unimplemented: with no peers a
    /// title has nothing to send them about.
    fn uds_call(&mut self, cmd: u32, ipc: &Ipc, mem: &mut GuestMemory, note: &mut String) -> CallStatus {
        use uds::*;
        let ok = |mem: &mut GuestMemory| ipc.reply(mem, cmd, &[0], &[]);
        let fail = |mem: &mut GuestMemory, code: u32| ipc.reply(mem, cmd, &[code], &[]);
        match cmd {
            0x01 | 0x1B => {
                let ev = match self.uds.event {
                    Some(h) => h,
                    None => {
                        let h = self.new_handle(KObj::Event { signaled: false, oneshot: true, name: "uds connection status".into() });
                        self.uds.event = Some(h);
                        h
                    }
                };
                self.uds.initialized = true;
                self.uds.status = NOT_CONNECTED;
                *note = format!("initialized; connection-status event 0x{ev:X}");
                ipc.reply(mem, cmd, &[0], &[copy_handles(1), ev]);
            }
            0x03 => {
                self.uds.initialized = false;
                self.uds.status = NOT_CONNECTED;
                *note = "shut down".into();
                ok(mem);
            }
            0x07 | 0x10 | 0x21 => ok(mem),
            0x08 => {
                if self.uds.status == HOST {
                    self.uds.status = NOT_CONNECTED;
                    self.uds_signal();
                    *note = "network destroyed".into();
                    ok(mem);
                } else {
                    *note = "not hosting: wrong status".into();
                    fail(mem, WRONG_STATUS);
                }
            }
            0x0A => {
                if self.uds.status == HOST {
                    *note = "host cannot disconnect: wrong status".into();
                    fail(mem, WRONG_STATUS);
                } else {
                    self.uds.status = NOT_CONNECTED;
                    self.uds_signal();
                    ok(mem);
                }
            }
            0x0B => {
                let host = self.uds.status == HOST;
                // ConnectionStatus (0x30 bytes): status, change reason, node id | changed
                // nodes << 16, nodes[16] as u16 pairs, then total/max nodes and the bitmask.
                let mut st = [0u32; 12];
                st[0] = self.uds.status;
                if host {
                    st[2] = 1;
                    st[3] = 1;
                    st[11] = 1 | (u32::from(self.uds.max_nodes) << 8) | (1 << 16);
                }
                let mut words = vec![0];
                words.extend_from_slice(&st);
                *note = format!("status {}", self.uds.status);
                ipc.reply(mem, cmd, &words, &[]);
            }
            0x0D => {
                let node = ipc.r(mem, 1) & 0xFFFF;
                let code = if !self.uds.initialized { NOT_INITIALIZED } else { NOT_FOUND };
                *note = format!("node {node}: no such node");
                fail(mem, code);
            }
            0x0F | 0x22 => {
                // Output: header [max size, used size, entries] and nothing else.
                let (max, desc_i) = (ipc.r(mem, 1), if cmd == 0x0F { 19 } else { 17 });
                let (desc, out) = (ipc.r(mem, desc_i), ipc.r(mem, desc_i + 1));
                if max >= 12 && mem.pages().is_range_mapped(out, 12) {
                    mem.write_u32(out, max);
                    mem.write_u32(out + 4, BEACON_REPLY_HEADER);
                    mem.write_u32(out + 8, 0);
                }
                *note = format!("scan: no networks (output 0x{out:08X}+0x{max:X})");
                ipc.reply(mem, cmd, &[0], &[desc, out]);
            }
            0x1A => {
                let channel = if self.uds.status == HOST { DEFAULT_CHANNEL } else { 0 };
                ipc.reply(mem, cmd, &[0, channel], &[]);
            }
            0x1D => {
                // Network info in static buffer 1: max_nodes at 0x1D.
                let info = ipc.r(mem, 3);
                self.uds.max_nodes = if mem.pages().is_range_mapped(info, 0x108) { mem.read_u8(info + 0x1D) } else { 0 };
                self.uds.status = HOST;
                self.uds_signal();
                *note = format!("hosting alone (max {} nodes)", self.uds.max_nodes);
                ok(mem);
            }
            _ => {
                *note = "unknown command: success, result word only".into();
                ok(mem);
                return CallStatus::Stubbed;
            }
        }
        CallStatus::Handled
    }

    fn uds_signal(&mut self) {
        if let Some(KObj::Event { signaled, .. }) = self.uds.event.and_then(|h| self.handles.get_mut(&h)) {
            *signaled = true;
        }
    }

    /// `frd:u` and `boss:U` answered as a console that is offline with nothing stored:
    /// success, every output zero (no friends, no presence, no storage, flags clear), and
    /// static-buffer outputs zero-filled. Response sizes follow Azahar's handlers
    /// (`frd.cpp`, `boss.cpp`); a command not listed gets the result word only. Logged as
    /// `Stubbed` so the report shows every hit.
    fn offline_stub(&mut self, service: &str, cmd: u32, ipc: &Ipc, mem: &mut GuestMemory, note: &mut String) -> CallStatus {
        // (normal words including the result, static buffer 0 output)
        let (normal, static_out) = match (service, cmd) {
            ("frd", 0x0001 | 0x0002) => (2, false),
            ("frd", 0x0005) => (5, false),
            ("frd", 0x0006) => (4, false),
            ("frd", 0x0007) => (3, false),
            ("frd", 0x0008 | 0x0017) => (1, true),
            ("frd", 0x0009) => (7, false),
            ("frd", 0x000A) => (25, false),
            ("frd", 0x0011) => (2, true),
            ("frd", 0x0032) => (1, false),
            ("boss", 0x0001 | 0x0002 | 0x0003 | 0x0008 | 0x0009 | 0x002F) => (1, false),
            ("boss", 0x0004 | 0x0007 | 0x000A) => (2, false),
            ("boss", 0x0030) => (3, false),
            _ => {
                *note = "stub: success, layout unknown (result word only)".into();
                ipc.reply(mem, cmd, &[0], &[]);
                return CallStatus::Stubbed;
            }
        };
        let words = vec![0u32; normal];
        let translate = if static_out {
            // The receiving static buffer 0 the title set up in its TLS (0x180: descriptor, 0x184: address).
            let tls = ipc.buf - 0x80;
            let (desc, addr) = (mem.read_u32(tls + 0x180), mem.read_u32(tls + 0x184));
            let size = (desc >> 14).min(0x1000);
            if size > 0 && mem.pages().is_range_mapped(addr, size) {
                mem.write_bytes(addr, &vec![0; size as usize]);
            }
            vec![(size << 14) | 2, addr]
        } else {
            Vec::new()
        };
        ipc.reply(mem, cmd, &words, &translate);
        *note = "stub: offline, empty data".into();
        CallStatus::Stubbed
    }

    fn ro_call(&mut self, cmd: u32, ipc: &Ipc, mem: &mut GuestMemory, rt: &mut RuntimeCtx, note: &mut String) -> CallStatus {
        let image_range = |a: u32, size: u32| a >= 0x0010_0000 && a.checked_add(size).is_some_and(|e| e <= 0x0400_0000);
        match cmd {
            0x1 => {
                let (buf, size, addr) = (ipc.r(mem, 1), ipc.r(mem, 2), ipc.r(mem, 3));
                *note = format!("crs buffer 0x{buf:08X} size 0x{size:X} -> 0x{addr:08X}");
                let res = if self.crs.is_some() {
                    0xD961_2FF9
                } else if buf & 0xFFF != 0 || addr & 0xFFF != 0 {
                    0xD901_2FF1
                } else if size & 0xFFF != 0 {
                    0xD901_2FF2
                } else if !image_range(addr, size) {
                    0xE161_2C0F
                } else if !mem.pages().alias(addr, buf, size) {
                    0xD8A1_2C08
                } else {
                    match ro::init_crs(mem, &mut self.ro_diag, addr, size) {
                        Ok(crs) => {
                            self.crs = Some(crs);
                            self.loaded_modules.push(super::LoadedModule { name: "static.crs".into(), address: addr, size, slot: None, functions: 0, unloaded: false });
                            0
                        }
                        Err(e) => e,
                    }
                };
                ipc.reply(mem, cmd, &[res], &[]);
                CallStatus::Handled
            }
            0x2 | 0x3 => {
                ipc.reply(mem, cmd, &[0], &[]);
                CallStatus::Stubbed
            }
            0x4 | 0x9 => {
                let a: Vec<u32> = (1..=11).map(|i| ipc.r(mem, i)).collect();
                let (buf, addr, size, data, zero, data_size, bss, bss_size, auto_link, fix_level) =
                    (a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8] & 0xFF != 0, a[9]);
                let res: Result<u32, u32> = (|| {
                    let crs = self.crs.ok_or(0xD961_2FF8u32)?;
                    if buf & 0xFFF != 0 || addr & 0xFFF != 0 {
                        return Err(0xD901_2FF1);
                    }
                    if size & 0xFFF != 0 {
                        return Err(0xD901_2FF2);
                    }
                    if !image_range(addr, size) {
                        return Err(0xE161_2C0F);
                    }
                    if zero != 0 {
                        return Err(0xD901_2C1D);
                    }
                    if !mem.pages().alias(addr, buf, size) {
                        return Err(0xD8A1_2C08);
                    }
                    let r = ro::load_cro(mem, &mut self.ro_diag, crs, addr, size, data, data_size, bss, bss_size, auto_link, fix_level, cmd == 0x9);
                    if r.is_err() {
                        mem.pages().unmap(addr, size);
                        self.unmaps += 1;
                    }
                    r
                })();
                let name = if res.is_ok() { CroHelper::new(addr).module_name(mem) } else { String::new() };
                *note = format!("{name} buffer 0x{buf:08X} -> 0x{addr:08X} size 0x{size:X} data 0x{data:08X}+0x{data_size:X} bss 0x{bss:08X}+0x{bss_size:X} auto_link {auto_link} fix {fix_level} -> {res:X?}");
                match res {
                    Ok(fixed) => {
                        self.on_module_loaded(rt, name, addr, size);
                        ipc.reply(mem, cmd, &[0, fixed], &[]);
                    }
                    Err(e) => ipc.reply(mem, cmd, &[e, 0], &[]),
                }
                CallStatus::Handled
            }
            0x5 => {
                // UnloadCRO(mapped address, zero, original buffer): take the module out of
                // the CRS lists and unmap it; the buffer (the title's own memory) stays.
                // Not done (Azahar also does them): unlinking imports other modules took
                // from this one, and un-rebasing the buffer contents.
                let (addr, buf) = (ipc.r(mem, 1), ipc.r(mem, 3));
                let res = match self.crs {
                    None => 0xD961_2FF8,
                    Some(_) if addr & 0xFFF != 0 => 0xD901_2FF1,
                    Some(crs) => {
                        let cro = CroHelper::new(addr);
                        let name = cro.module_name(mem);
                        let size = self.loaded_modules.iter().rev().find(|m| m.address == addr && !m.unloaded).map(|m| m.size);
                        match size {
                            Some(size) => {
                                let listed = cro.unregister(mem, crs);
                                mem.pages().unmap(addr, size);
                                self.unmaps += 1;
                                if let Some(m) = self.loaded_modules.iter_mut().rev().find(|m| m.address == addr && !m.unloaded) {
                                    m.unloaded = true;
                                    // Forget the base, or address lookups by slot (`--compare`,
                                    // backtraces) keep finding this module once another CRO
                                    // is loaded at the same address.
                                    if let Some(b) = m.slot.and_then(|s| rt.module_bases.get_mut(s)) {
                                        if *b == addr {
                                            *b = 0;
                                        }
                                    }
                                }
                                *note = format!("{name} at 0x{addr:08X} (+0x{size:X}), buffer 0x{buf:08X}{}", if listed { "" } else { "; was in no CRS list" });
                                0
                            }
                            None => {
                                *note = format!("0x{addr:08X}: no module loaded there");
                                0xD9A1_2C0A
                            }
                        }
                    }
                };
                ipc.reply(mem, cmd, &[res], &[]);
                CallStatus::Handled
            }
            0x6 => {
                let addr = ipc.r(mem, 1);
                let res = match self.crs {
                    Some(crs) => match CroHelper::new(addr).link(mem, &mut self.ro_diag, crs, false) {
                        Ok(()) => 0,
                        Err(e) => e,
                    },
                    None => 0xD961_2FF8,
                };
                ipc.reply(mem, cmd, &[res], &[]);
                CallStatus::Handled
            }
            _ => {
                ipc.reply(mem, cmd, &[0], &[]);
                CallStatus::Unimplemented
            }
        }
    }
}
