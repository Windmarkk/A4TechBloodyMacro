use crate::hid::{HidrawDevice, REPORT_LEN};
use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

pub const REPORT_ID: u8 = 0x07;
pub const MCU_BASE: u32 = 0xE200;
pub const MCU_TOTAL_LEN: usize = 0x0440; // 0xE200..0xE63F (34 chunks of 32 bytes)
pub const MCU_CHECKSUM_END: usize = 0x0422; // 0xE200..0xE621
pub const SPI_MACRO_BASE: u32 = 0x040000;
pub const SPI_REGION_LEN: usize = 0x1900; // 6400 bytes (2x 4KB sectors: 0x40000, 0x41000)
pub const SPI_SECTOR_SIZE: usize = 0x1000;

/// Known-good Bloody W90 MCU config template (1088 bytes, base Macro 0 length = 11 words).
/// Needed because Bloody W90 firmware blocks reading 0xE208..0xE63F via 0x2F (returns zeros).
const BASE_MCU_TEMPLATE: &[u8; MCU_TOTAL_LEN] = include_bytes!("base_mcu.bin");
const BASE_MCU_M0_WORDS: i32 = 11;

// Standard Left Click mapping signature at 0xE268..0xE26B (always protected)
const EXPECTED_LEFT_BTN: [u8; 4] = [0x01, 0x25, 0x01, 0x24];

// MCU config offsets relative to MCU_BASE (0xE200)
const OFF_MAGIC: usize = 0x0000;
const OFF_CHECKSUM: usize = 0x0004;
const OFF_LEFT_BTN: usize = 0x0068; // 0xE268
const OFF_RIGHT_BTN: usize = 0x006C; // 0xE26C
const OFF_MIDDLE_BTN: usize = 0x0070; // 0xE270
const OFF_MOUSE4_BTN: usize = 0x0074; // 0xE274
const OFF_MOUSE5_BTN: usize = 0x0078; // 0xE278

// Pointer table entries (u32 LE, relative to MCU_BASE)
const OFF_PTR_TABLE_START: usize = 0x03F6; // 0xE5F6
const OFF_PTR_MACRO0: usize = 0x0402; // 0xE602 (slot 3, value 0)
const OFF_PTR_MACRO1: usize = 0x0406; // 0xE606 (slot 4, starts right after Macro 0)
const PTR_TABLE_COUNT: usize = 11; // 0xE5F6 .. 0xE622 (11 x 4 bytes)

// Macro VM 16-bit instructions (little-endian [param, opcode])
const INST_TOGGLE_START: [u8; 2] = [0x21, 0x26];
const INST_RET: [u8; 2] = [0x2F, 0x26];
const INST_NOP: [u8; 2] = [0x2E, 0x26];
const INST_STOP_MACRO: [u8; 2] = [0x2D, 0x26];
const INST_CALL_MACRO0: [u8; 2] = [0x03, 0xB0]; // Call slot 3 (0xE602)

const OP_MOUSE_UP: u8 = 0x24;
const OP_MOUSE_DOWN: u8 = 0x25;
const OP_DELAY: u8 = 0x28;
const OP_REL_JUMP: u8 = 0x1F;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Tr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetButton {
    Mouse4,
    Mouse5,
    Middle,
    Right,
}

impl TargetButton {
    pub const ALL: [TargetButton; 4] = [
        TargetButton::Mouse4,
        TargetButton::Mouse5,
        TargetButton::Middle,
        TargetButton::Right,
    ];

    pub fn mcu_offset(self) -> usize {
        match self {
            TargetButton::Mouse4 => OFF_MOUSE4_BTN,
            TargetButton::Mouse5 => OFF_MOUSE5_BTN,
            TargetButton::Middle => OFF_MIDDLE_BTN,
            TargetButton::Right => OFF_RIGHT_BTN,
        }
    }

    pub fn default_bytes(self) -> [u8; 4] {
        match self {
            TargetButton::Mouse4 => [0x08, 0x25, 0x08, 0x24],
            TargetButton::Mouse5 => [0x10, 0x25, 0x10, 0x24],
            TargetButton::Middle => [0x04, 0x25, 0x04, 0x24],
            TargetButton::Right => [0x02, 0x25, 0x02, 0x24],
        }
    }

    pub fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (TargetButton::Mouse4, Lang::En) => "Mouse 4 (Back)",
            (TargetButton::Mouse5, Lang::En) => "Mouse 5 (Forward)",
            (TargetButton::Middle, Lang::En) => "Middle Click",
            (TargetButton::Right, Lang::En) => "Right Click",
            (TargetButton::Mouse4, Lang::Tr) => "Mouse 4 (Geri)",
            (TargetButton::Mouse5, Lang::Tr) => "Mouse 5 (İleri)",
            (TargetButton::Middle, Lang::Tr) => "Orta Tık",
            (TargetButton::Right, Lang::Tr) => "Sağ Tık",
        }
    }

    pub fn short_label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (TargetButton::Mouse4, _) => "Mouse 4",
            (TargetButton::Mouse5, _) => "Mouse 5",
            (TargetButton::Middle, Lang::En) => "Middle",
            (TargetButton::Middle, Lang::Tr) => "Orta Tık",
            (TargetButton::Right, Lang::En) => "Right",
            (TargetButton::Right, Lang::Tr) => "Sağ Tık",
        }
    }
}

fn apply_target_button_mapping(mcu: &mut [u8], target: TargetButton, release_inst: [u8; 2]) {
    for btn in TargetButton::ALL {
        let off = btn.mcu_offset();
        mcu[off..off + 4].copy_from_slice(&btn.default_bytes());
    }
    let off = target.mcu_offset();
    mcu[off..off + 2].copy_from_slice(&INST_CALL_MACRO0);
    mcu[off + 2..off + 4].copy_from_slice(&release_inst);
}

/// Detect which physical target button currently has Macro 0 assigned in an MCU buffer.
pub fn detect_target_button(mcu: &[u8]) -> TargetButton {
    for btn in TargetButton::ALL {
        let off = btn.mcu_offset();
        if mcu.len() >= off + 2 && mcu[off..off + 2] == INST_CALL_MACRO0 {
            return btn;
        }
    }
    TargetButton::Mouse4
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,    // Mouse 4
    Forward, // Mouse 5
}

impl MouseButton {
    pub const ALL: [MouseButton; 5] = [
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
        MouseButton::Back,
        MouseButton::Forward,
    ];

    pub fn mask(self) -> u8 {
        match self {
            MouseButton::Left => 0x01,
            MouseButton::Right => 0x02,
            MouseButton::Middle => 0x04,
            MouseButton::Back => 0x08,
            MouseButton::Forward => 0x10,
        }
    }

    pub fn from_mask(m: u8) -> Option<Self> {
        match m {
            0x01 => Some(MouseButton::Left),
            0x02 => Some(MouseButton::Right),
            0x04 => Some(MouseButton::Middle),
            0x08 => Some(MouseButton::Back),
            0x10 => Some(MouseButton::Forward),
            _ => None,
        }
    }

    pub fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (MouseButton::Left, Lang::En) => "Left Click",
            (MouseButton::Right, Lang::En) => "Right Click",
            (MouseButton::Middle, Lang::En) => "Middle Click",
            (MouseButton::Back, Lang::En) => "Mouse 4 (Back)",
            (MouseButton::Forward, Lang::En) => "Mouse 5 (Forward)",
            (MouseButton::Left, Lang::Tr) => "Sol Tık",
            (MouseButton::Right, Lang::Tr) => "Sağ Tık",
            (MouseButton::Middle, Lang::Tr) => "Orta Tık",
            (MouseButton::Back, Lang::Tr) => "Mouse 4 (Geri)",
            (MouseButton::Forward, Lang::Tr) => "Mouse 5 (İleri)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepAction {
    Click,   // Press + Delay + Release + Delay
    Press,   // Press + Delay
    Release, // Release + Delay
}

impl StepAction {
    pub fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (StepAction::Click, Lang::En) => "Click (Down+Up)",
            (StepAction::Press, Lang::En) => "Press (Down)",
            (StepAction::Release, Lang::En) => "Release (Up)",
            (StepAction::Click, Lang::Tr) => "Tıkla (Bas+Bırak)",
            (StepAction::Press, Lang::Tr) => "Bas (Down)",
            (StepAction::Release, Lang::Tr) => "Bırak (Up)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerMode {
    Toggle,     // Press once to start loop, press again to stop
    HoldToLoop, // Loop while held, stop on release
    OneShot,    // Run once on press
}

impl TriggerMode {
    pub fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (TriggerMode::Toggle, Lang::En) => "Toggle (Press: Start / Press again: Stop)",
            (TriggerMode::HoldToLoop, Lang::En) => "Hold-to-Loop (Repeat while held / Release: Stop)",
            (TriggerMode::OneShot, Lang::En) => "One-Shot (Run once on press)",
            (TriggerMode::Toggle, Lang::Tr) => "Toggle (Bas: Başlat / Tekrar Bas: Durdur)",
            (TriggerMode::HoldToLoop, Lang::Tr) => "Basılı Tut (Hold-to-Loop / Bırak: Durdur)",
            (TriggerMode::OneShot, Lang::Tr) => "Tek Seferlik (One-Shot)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroStep {
    pub button: MouseButton,
    pub action: StepAction,
    pub delay_ms: u32,
}

#[derive(Debug, Clone)]
pub struct DeviceSnapshot {
    pub jedec_id: [u8; 3],
    pub mcu: Vec<u8>,
    pub spi: Vec<u8>,
}

/// Compute the exact 32-bit Bloody W90 weighted checksum stored at MCU 0xE204..0xE207.
pub fn compute_checksum(mcu: &[u8], spi: &[u8]) -> u32 {
    let mut lo: u16 = 0;
    let mut hi: u16 = 0;

    let mcu_end = MCU_CHECKSUM_END.min(mcu.len());
    for (i, chunk) in mcu[8..mcu_end].chunks_exact(2).enumerate() {
        let w = u16::from_le_bytes([chunk[0], chunk[1]]);
        let idx = (i + 4) as u16;
        lo = lo.wrapping_add(w);
        hi = hi.wrapping_add(idx.wrapping_mul(w));
    }

    for (i, chunk) in spi.chunks_exact(2).enumerate() {
        let w = u16::from_le_bytes([chunk[0], chunk[1]]);
        let idx = i as u16;
        lo = lo.wrapping_add(w);
        hi = hi.wrapping_add(idx.wrapping_mul(w));
    }

    ((hi as u32) << 16) | (lo as u32)
}

fn push_delay(out: &mut Vec<u8>, mut ms: u32) {
    while ms > 0 {
        let chunk = ms.min(255) as u8;
        out.push(chunk);
        out.push(OP_DELAY);
        ms -= chunk as u32;
    }
}

/// Compile a list of MacroSteps and TriggerMode into Bloody W90 16-bit bytecode.
pub fn compile_macro(steps: &[MacroStep], mode: TriggerMode) -> Result<Vec<u8>, String> {
    if steps.is_empty() {
        return Err("Add at least 1 macro step.".to_string());
    }

    let mut body = Vec::new();
    for step in steps {
        let mask = step.button.mask();
        match step.action {
            StepAction::Click => {
                body.push(mask);
                body.push(OP_MOUSE_DOWN);
                push_delay(&mut body, step.delay_ms);
                body.push(mask);
                body.push(OP_MOUSE_UP);
                push_delay(&mut body, step.delay_ms);
            }
            StepAction::Press => {
                body.push(mask);
                body.push(OP_MOUSE_DOWN);
                push_delay(&mut body, step.delay_ms);
            }
            StepAction::Release => {
                body.push(mask);
                body.push(OP_MOUSE_UP);
                push_delay(&mut body, step.delay_ms);
            }
        }
    }

    let body_words = body.len() / 2;
    if matches!(mode, TriggerMode::Toggle | TriggerMode::HoldToLoop) && body_words > 128 {
        return Err(format!(
            "Loop body too long ({body_words} instructions, max 128). Reduce steps or very long delays."
        ));
    }

    let mut out = Vec::new();
    match mode {
        TriggerMode::Toggle => {
            out.extend_from_slice(&INST_TOGGLE_START);
            out.extend_from_slice(&body);
            let jump = (-(body_words as i32)) as i8 as u8;
            out.push(jump);
            out.push(OP_REL_JUMP);
            out.extend_from_slice(&INST_RET);
        }
        TriggerMode::HoldToLoop => {
            out.extend_from_slice(&body);
            let jump = (-(body_words as i32)) as i8 as u8;
            out.push(jump);
            out.push(OP_REL_JUMP);
            out.extend_from_slice(&INST_RET);
        }
        TriggerMode::OneShot => {
            out.extend_from_slice(&body);
            out.extend_from_slice(&INST_RET);
        }
    }

    Ok(out)
}

/// Disassemble macro bytecode into human-readable lines for GUI preview.
pub fn disassemble_macro(bytecode: &[u8], lang: Lang) -> String {
    let mut lines = Vec::new();
    for (idx, chunk) in bytecode.chunks_exact(2).enumerate() {
        let p = chunk[0];
        let op = chunk[1];
        let desc = match [p, op] {
            INST_TOGGLE_START => "TOGGLE_START".to_string(),
            INST_RET => "END (RET)".to_string(),
            INST_NOP => "NOP".to_string(),
            _ => match op {
                OP_MOUSE_DOWN => {
                    let name = MouseButton::from_mask(p)
                        .map(|b| b.label(lang))
                        .unwrap_or("Unknown Button");
                    format!("MOUSE_DOWN {name} (0x{p:02x})")
                }
                OP_MOUSE_UP => {
                    let name = MouseButton::from_mask(p)
                        .map(|b| b.label(lang))
                        .unwrap_or("Unknown Button");
                    format!("MOUSE_UP   {name} (0x{p:02x})")
                }
                OP_DELAY => format!("DELAY      {p} ms"),
                OP_REL_JUMP => format!("LOOP_JUMP  {} instr", p as i8),
                _ => format!("RAW        {:02x} {:02x}", p, op),
            },
        };
        lines.push(format!("{idx:02}: {:02x} {:02x}  ; {desc}", p, op));
    }
    lines.join("\n")
}

/// Decompile existing Macro 0 from a device snapshot into (TargetButton, TriggerMode, Vec<MacroStep>).
pub fn decompile_macro0(snapshot: &DeviceSnapshot) -> (TargetButton, TriggerMode, Vec<MacroStep>) {
    let m1_words = u32::from_le_bytes(
        snapshot.mcu[OFF_PTR_MACRO1..OFF_PTR_MACRO1 + 4]
            .try_into()
            .unwrap_or([0; 4]),
    ) & 0x00FF_FFFF;

    let max_bytes = ((m1_words as usize) * 2).min(snapshot.spi.len());
    let slice = &snapshot.spi[..max_bytes];

    let target = detect_target_button(&snapshot.mcu);
    let rel_off = target.mcu_offset() + 2;
    let release_inst = [snapshot.mcu[rel_off], snapshot.mcu[rel_off + 1]];

    let mut pos = 0;
    let has_toggle = slice.len() >= 2 && slice[0..2] == INST_TOGGLE_START;
    if has_toggle {
        pos = 2;
    }

    let mut has_jump = false;
    let mut raw_events: Vec<(MouseButton, bool, u32)> = Vec::new(); // (btn, is_down, delay_after)

    while pos + 2 <= slice.len() {
        let p = slice[pos];
        let op = slice[pos + 1];
        pos += 2;
        if [p, op] == INST_RET {
            break;
        }
        if op == OP_REL_JUMP {
            has_jump = true;
            continue;
        }
        if op == OP_DELAY {
            if let Some(last) = raw_events.last_mut() {
                last.2 += p as u32;
            }
            continue;
        }
        if (op == OP_MOUSE_DOWN || op == OP_MOUSE_UP) && MouseButton::from_mask(p).is_some() {
            raw_events.push((MouseButton::from_mask(p).unwrap(), op == OP_MOUSE_DOWN, 0));
        }
    }

    // Coalesce (Down, d) + (Up, d) of the same button into Click
    let mut steps = Vec::new();
    let mut i = 0;
    while i < raw_events.len() {
        if i + 1 < raw_events.len()
            && raw_events[i].1
            && !raw_events[i + 1].1
            && raw_events[i].0 == raw_events[i + 1].0
            && raw_events[i].2 == raw_events[i + 1].2
        {
            steps.push(MacroStep {
                button: raw_events[i].0,
                action: StepAction::Click,
                delay_ms: raw_events[i].2,
            });
            i += 2;
        } else {
            steps.push(MacroStep {
                button: raw_events[i].0,
                action: if raw_events[i].1 {
                    StepAction::Press
                } else {
                    StepAction::Release
                },
                delay_ms: raw_events[i].2,
            });
            i += 1;
        }
    }

    let mode = if has_toggle {
        TriggerMode::Toggle
    } else if has_jump || release_inst == INST_STOP_MACRO {
        TriggerMode::HoldToLoop
    } else {
        TriggerMode::OneShot
    };

    (target, mode, steps)
}

/// Patch a cloned DeviceSnapshot with new Macro 0 bytecode, target button & trigger mode,
/// shifting all subsequent macro/RGB pointers and recomputing the exact 32-bit checksum.
pub fn patch_snapshot_macro0(
    snapshot: &DeviceSnapshot,
    new_macro0: &[u8],
    mode: TriggerMode,
    target: TargetButton,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    if new_macro0.len() % 2 != 0 {
        return Err("Bytecode uzunluğu çift byte olmalıdır.".to_string());
    }
    if snapshot.mcu.len() < MCU_TOTAL_LEN || snapshot.spi.len() < SPI_REGION_LEN {
        return Err("Cihaz bellek görüntüsü eksik.".to_string());
    }

    let mut mcu = snapshot.mcu.clone();
    let old_m1_raw = u32::from_le_bytes(mcu[OFF_PTR_MACRO1..OFF_PTR_MACRO1 + 4].try_into().unwrap());
    let old_m0_words = (old_m1_raw & 0x00FF_FFFF) as usize;
    let old_m0_bytes = old_m0_words * 2;
    if old_m0_bytes > snapshot.spi.len() {
        return Err(format!(
            "Geçersiz mevcut Macro 0 uzunluğu ({old_m0_bytes} byte)."
        ));
    }

    let new_m0_words = new_macro0.len() / 2;
    let delta_words = new_m0_words as i32 - old_m0_words as i32;

    // Rebuild SPI image: new_macro0 + remainder of old SPI
    let mut spi = Vec::with_capacity(SPI_REGION_LEN);
    spi.extend_from_slice(new_macro0);
    spi.extend_from_slice(&snapshot.spi[old_m0_bytes..]);

    // Ensure SPI image stays aligned to 32 bytes and at least SPI_REGION_LEN
    if spi.len() > SPI_REGION_LEN {
        // Trim trailing zeros if they were just padding, otherwise round up to 32B
        let trimmed_len = spi
            .iter()
            .rposition(|&b| b != 0)
            .map(|p| p + 1)
            .unwrap_or(0);
        if trimmed_len <= SPI_REGION_LEN {
            spi.truncate(SPI_REGION_LEN);
        } else {
            let aligned = (trimmed_len + 31) & !31;
            spi.resize(aligned, 0);
        }
    } else {
        spi.resize(SPI_REGION_LEN, 0);
    }

    // Update all macro/RGB pointers in 0xE5F6..0xE622 except Macro 0 itself (offset 0)
    for idx in 0..PTR_TABLE_COUNT {
        let off = OFF_PTR_TABLE_START + idx * 4;
        if off == OFF_PTR_MACRO0 {
            mcu[off..off + 4].copy_from_slice(&0u32.to_le_bytes());
            continue;
        }
        let val = u32::from_le_bytes(mcu[off..off + 4].try_into().unwrap());
        let flags = val & 0xFF00_0000;
        let ptr = (val & 0x00FF_FFFF) as i32;
        if ptr > 0 {
            let new_ptr = ptr + delta_words;
            if new_ptr < 0 {
                return Err("Pointer tablosu taşma hatası.".to_string());
            }
            let updated = flags | (new_ptr as u32 & 0x00FF_FFFF);
            mcu[off..off + 4].copy_from_slice(&updated.to_le_bytes());
        }
    }

    // Reset all assignable buttons to defaults, then assign selected target button -> Macro 0
    let rel = match mode {
        TriggerMode::HoldToLoop => INST_STOP_MACRO,
        TriggerMode::Toggle | TriggerMode::OneShot => INST_NOP,
    };
    apply_target_button_mapping(&mut mcu, target, rel);

    // Recompute exact 32-bit checksum
    let csum = compute_checksum(&mcu, &spi);
    mcu[OFF_MAGIC..OFF_MAGIC + 4].copy_from_slice(&[0xA4, 0xA4, 0xA4, 0xA4]);
    mcu[OFF_CHECKSUM..OFF_CHECKSUM + 4].copy_from_slice(&csum.to_le_bytes());

    Ok((mcu, spi))
}

// ============================================================================
// Low-level Bloody W90 USB HID Protocol Operations
// ============================================================================

fn make_cmd(cmd: u8) -> [u8; REPORT_LEN] {
    let mut buf = [0u8; REPORT_LEN];
    buf[0] = REPORT_ID;
    buf[1] = cmd;
    buf
}

fn spi_xfer(dev: &HidrawDevice, tx: &[u8], read_reply: bool) -> Result<[u8; REPORT_LEN], String> {
    if tx.len() > 56 {
        return Err("SPI paketi 56 byte sınırını aşıyor.".to_string());
    }
    let mut pkt = make_cmd(0x21);
    pkt[7] = tx.len() as u8;
    pkt[8..8 + tx.len()].copy_from_slice(tx);
    if read_reply {
        dev.exchange(&pkt)
    } else {
        dev.send_feature_report(&pkt)?;
        Ok([0u8; REPORT_LEN])
    }
}

fn spi_wren(dev: &HidrawDevice) -> Result<(), String> {
    spi_xfer(dev, &[0x06], false)?;
    Ok(())
}

fn spi_wait_ready(dev: &HidrawDevice) -> Result<(), String> {
    for _ in 0..500 {
        let resp = spi_xfer(dev, &[0x05, 0x00], true)?;
        if (resp[9] & 0x01) == 0 {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(1));
    }
    Err("SPI flash hazır bekleme zaman aşımı (WIP bit=1).".to_string())
}

fn spi_enter_mode(dev: &HidrawDevice, enable: bool) -> Result<(), String> {
    let mut pkt = make_cmd(0x20);
    if enable {
        pkt[7] = 0x01;
        dev.exchange(&pkt)?;
    } else {
        dev.send_feature_report(&pkt)?;
    }
    Ok(())
}

fn mcu_read_chunk(dev: &HidrawDevice, addr: u32, dwords: u32) -> Result<Vec<u8>, String> {
    let mut pkt = make_cmd(0x2F);
    pkt[2] = 0x00; // read
    pkt[24..28].copy_from_slice(&dwords.to_le_bytes());
    pkt[28..32].copy_from_slice(&addr.to_le_bytes());
    let resp = dev.exchange(&pkt)?;
    let nbytes = (dwords as usize) * 4;
    Ok(resp[32..32 + nbytes].to_vec())
}

fn mcu_write_chunk(dev: &HidrawDevice, addr: u32, data: &[u8]) -> Result<(), String> {
    let dwords = (data.len() / 4) as u32;
    let mut pkt = make_cmd(0x2F);
    pkt[2] = 0x01; // write
    pkt[24..28].copy_from_slice(&dwords.to_le_bytes());
    pkt[28..32].copy_from_slice(&addr.to_le_bytes());
    pkt[32..32 + data.len()].copy_from_slice(data);
    dev.send_feature_report(&pkt)?;
    thread::sleep(Duration::from_millis(7));
    Ok(())
}

/// Scan SPI macro region from 0x40000 for the end of Macro 0 (first 2F 26 RET instruction).
fn find_macro0_words_in_spi(spi: &[u8]) -> Option<usize> {
    for (idx, chunk) in spi.chunks_exact(2).enumerate() {
        if chunk == INST_RET {
            return Some(idx + 1);
        }
        if idx > 256 {
            break;
        }
    }
    None
}

/// Read live SPI macro region (0x40000..0x418FF) and MCU header (0xE200..0xE207),
/// then reconstruct the full 1088-byte MCU config from BASE_MCU_TEMPLATE.
pub fn read_device_snapshot(dev: &HidrawDevice) -> Result<DeviceSnapshot, String> {
    // 1. Ping (0x05)
    let _ = dev.exchange(&make_cmd(0x05))?;

    // 2. Read 8-byte MCU header (magic + live checksum; firmware blocks reading 0xE208..0xE63F)
    let hdr = mcu_read_chunk(dev, MCU_BASE, 2)?;
    let live_csum = u32::from_le_bytes(hdr[4..8].try_into().unwrap_or([0; 4]));

    // 3. Enter SPI mode, read JEDEC ID (0x9F), read SPI macro region (0x03)
    spi_enter_mode(dev, true)?;
    let jedec_res = (|| -> Result<([u8; 3], Vec<u8>), String> {
        let jresp = spi_xfer(dev, &[0x9F, 0x00, 0x00, 0x00], true)?;
        let jedec = [jresp[9], jresp[10], jresp[11]];

        let mut spi = Vec::with_capacity(SPI_REGION_LEN);
        let mut s_off = 0usize;
        while s_off < SPI_REGION_LEN {
            let addr = SPI_MACRO_BASE + s_off as u32;
            let mut tx = [0u8; 36]; // 4-byte cmd+addr + 32-byte dummy
            tx[0] = 0x03; // SPI Read Data
            tx[1] = ((addr >> 16) & 0xFF) as u8;
            tx[2] = ((addr >> 8) & 0xFF) as u8;
            tx[3] = (addr & 0xFF) as u8;
            let resp = spi_xfer(dev, &tx, true)?;
            spi.extend_from_slice(&resp[12..44]);
            s_off += 32;
        }
        Ok((jedec, spi))
    })();

    // Always exit SPI mode even if read failed
    let _ = spi_enter_mode(dev, false);
    let (jedec_id, spi) = jedec_res?;

    // 4. Reconstruct MCU config from golden template shifted to match live SPI Macro 0 length
    let mut mcu = BASE_MCU_TEMPLATE.to_vec();
    let live_m0_words = find_macro0_words_in_spi(&spi).unwrap_or(BASE_MCU_M0_WORDS as usize) as i32;
    let delta_words = live_m0_words - BASE_MCU_M0_WORDS;
    if delta_words != 0 {
        for idx in 0..PTR_TABLE_COUNT {
            let off = OFF_PTR_TABLE_START + idx * 4;
            if off == OFF_PTR_MACRO0 {
                continue;
            }
            let val = u32::from_le_bytes(mcu[off..off + 4].try_into().unwrap());
            let flags = val & 0xFF00_0000;
            let ptr = (val & 0x00FF_FFFF) as i32;
            if ptr > 0 {
                let updated = flags | ((ptr + delta_words) as u32 & 0x00FF_FFFF);
                mcu[off..off + 4].copy_from_slice(&updated.to_le_bytes());
            }
        }
    }

    // Auto-detect which target button & release mode is currently active by matching live_csum
    let mut matched = false;
    'search: for target in TargetButton::ALL {
        for rel in [INST_NOP, INST_STOP_MACRO] {
            apply_target_button_mapping(&mut mcu, target, rel);
            if compute_checksum(&mcu, &spi) == live_csum {
                matched = true;
                break 'search;
            }
        }
    }
    if !matched {
        apply_target_button_mapping(&mut mcu, TargetButton::Mouse4, INST_NOP);
    }

    // Keep live header (magic + checksum) so GUI can display checksum match status
    mcu[0..8].copy_from_slice(&hdr[0..8]);

    Ok(DeviceSnapshot { jedec_id, mcu, spi })
}

/// Save a backup of MCU + SPI memory to disk.
pub fn save_backup(snapshot: &DeviceSnapshot, dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Yedek klasörü oluşturulamadı: {e}"))?;
    fs::write(dir.join("mcu_e200.bin"), &snapshot.mcu)
        .map_err(|e| format!("MCU yedeği yazılamadı: {e}"))?;
    fs::write(dir.join("spi_40000.bin"), &snapshot.spi)
        .map_err(|e| format!("SPI yedeği yazılamadı: {e}"))?;
    Ok(())
}

/// Flash modified MCU config and SPI macro region to the Bloody W90 mouse,
/// following the exact Windows driver write + commit + reload sequence.
pub fn write_device_config(
    dev: &HidrawDevice,
    mcu: &[u8],
    spi: &[u8],
) -> Result<(), String> {
    if mcu.len() < MCU_TOTAL_LEN {
        return Err("MCU tamponu beklenenden kısa.".to_string());
    }
    if mcu[OFF_LEFT_BTN..OFF_LEFT_BTN + 4] != EXPECTED_LEFT_BTN {
        return Err(
            "Safety block: Left Click mapping is invalid, write aborted.".to_string(),
        );
    }
    for btn in TargetButton::ALL {
        let off = btn.mcu_offset();
        let slot = &mcu[off..off + 4];
        let is_default = slot == btn.default_bytes();
        let is_macro = slot[0..2] == INST_CALL_MACRO0
            && (slot[2..4] == INST_NOP || slot[2..4] == INST_STOP_MACRO);
        if !is_default && !is_macro {
            return Err(format!(
                "Safety block: button slot 0x{:04x} has unexpected bytes {:02x?}, write aborted.",
                MCU_BASE as usize + off,
                slot
            ));
        }
    }

    // 1. Pre-write handshake (0x05, 0x2F read header, 0x0E, 0x20 enter SPI mode)
    let _ = dev.exchange(&make_cmd(0x05))?;
    let _ = mcu_read_chunk(dev, MCU_BASE, 2)?;
    let _ = dev.exchange(&make_cmd(0x0E))?;
    spi_enter_mode(dev, true)?;

    // 2. Verify SPI flash responds to JEDEC ID (0x9F)
    let jresp = spi_xfer(dev, &[0x9F, 0x00, 0x00, 0x00], true)?;
    if jresp[9] == 0x00 || jresp[9] == 0xFF {
        let _ = spi_enter_mode(dev, false);
        return Err(format!(
            "SPI Flash JEDEC ID geçersiz ({:02x} {:02x} {:02x}), yazma iptal edildi.",
            jresp[9], jresp[10], jresp[11]
        ));
    }

    // 3. Erase required 4KB sectors (0x40000, 0x41000, ...)
    let num_sectors = (spi.len() + SPI_SECTOR_SIZE - 1) / SPI_SECTOR_SIZE;
    for sec in 0..num_sectors {
        let addr = SPI_MACRO_BASE + (sec * SPI_SECTOR_SIZE) as u32;
        spi_wren(dev)?;
        spi_xfer(
            dev,
            &[
                0x20,
                ((addr >> 16) & 0xFF) as u8,
                ((addr >> 8) & 0xFF) as u8,
                (addr & 0xFF) as u8,
            ],
            false,
        )?;
        spi_wait_ready(dev)?;
    }

    // 4. Page-program SPI flash in 32-byte chunks
    let mut off = 0usize;
    while off < spi.len() {
        let end = (off + 32).min(spi.len());
        let chunk = &spi[off..end];
        let addr = SPI_MACRO_BASE + off as u32;

        spi_wren(dev)?;
        let mut tx = Vec::with_capacity(4 + chunk.len());
        tx.push(0x02); // Page Program
        tx.push(((addr >> 16) & 0xFF) as u8);
        tx.push(((addr >> 8) & 0xFF) as u8);
        tx.push((addr & 0xFF) as u8);
        tx.extend_from_slice(chunk);
        spi_xfer(dev, &tx, false)?;
        spi_wait_ready(dev)?;

        off += 32;
    }

    // 5. Write MCU config (0xE200..0xE63F) with magic=FFFFFFFF first, then commit magic=A4A4A4A4
    let mut first_chunk = mcu[0..32].to_vec();
    first_chunk[0..4].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
    mcu_write_chunk(dev, MCU_BASE, &first_chunk)?;

    let mut m_off = 32usize;
    while m_off < MCU_TOTAL_LEN {
        mcu_write_chunk(dev, MCU_BASE + m_off as u32, &mcu[m_off..m_off + 32])?;
        m_off += 32;
    }

    // Final commit marker at 0xE200: A4 A4 A4 A4
    mcu_write_chunk(dev, MCU_BASE, &[0xA4, 0xA4, 0xA4, 0xA4])?;

    // 6. Exit SPI mode and reload mouse config (exact post-commit sequence)
    spi_enter_mode(dev, false)?;
    thread::sleep(Duration::from_millis(12));

    let _ = dev.exchange(&make_cmd(0x0E))?;
    let mut p0e = make_cmd(0x0E);
    p0e[2] = 0x80;
    p0e[9..13].copy_from_slice(&[0x64, 0x64, 0x64, 0x64]);
    let _ = dev.send_feature_report(&p0e);

    let mut p0f = make_cmd(0x0F);
    p0f[8] = 0x07;
    let _ = dev.exchange(&p0f);

    let mut p0c = make_cmd(0x0C);
    p0c[8] = 0x06;
    p0c[9] = 0x80;
    p0c[10] = 0x01;
    let _ = dev.send_feature_report(&p0c);

    let mut p03_5 = make_cmd(0x03);
    p03_5[2] = 0x06;
    p03_5[3] = 0x05;
    let _ = dev.exchange(&p03_5);

    let mut p03_6 = make_cmd(0x03);
    p03_6[2] = 0x06;
    p03_6[3] = 0x06;
    let _ = dev.send_feature_report(&p03_6);

    let _ = dev.send_feature_report(&make_cmd(0x0A));
    let _ = dev.exchange(&p03_5);
    let _ = dev.send_feature_report(&p03_6);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compile_sonolsun_sessions() {
        // S0: 1 left press + 64ms delay in Toggle mode -> 2126 0125 4028 fe1f 2f26
        let s0 = compile_macro(
            &[MacroStep {
                button: MouseButton::Left,
                action: StepAction::Press,
                delay_ms: 64,
            }],
            TriggerMode::Toggle,
        )
        .unwrap();
        assert_eq!(s0, [0x21, 0x26, 0x01, 0x25, 0x40, 0x28, 0xfe, 0x1f, 0x2f, 0x26]);

        // S3: 2 middle clicks (4 events) + 64ms delay in Toggle mode
        let s3 = compile_macro(
            &[
                MacroStep {
                    button: MouseButton::Middle,
                    action: StepAction::Click,
                    delay_ms: 64,
                },
                MacroStep {
                    button: MouseButton::Middle,
                    action: StepAction::Click,
                    delay_ms: 64,
                },
            ],
            TriggerMode::Toggle,
        )
        .unwrap();
        assert_eq!(
            s3,
            [
                0x21, 0x26, 0x04, 0x25, 0x40, 0x28, 0x04, 0x24, 0x40, 0x28, 0x04, 0x25, 0x40, 0x28,
                0x04, 0x24, 0x40, 0x28, 0xf8, 0x1f, 0x2f, 0x26
            ]
        );

        // mouse2:S0: 1 right press + 64ms in HoldToLoop mode -> 0225 4028 fe1f 2f26
        let m2 = compile_macro(
            &[MacroStep {
                button: MouseButton::Right,
                action: StepAction::Press,
                delay_ms: 64,
            }],
            TriggerMode::HoldToLoop,
        )
        .unwrap();
        assert_eq!(m2, [0x02, 0x25, 0x40, 0x28, 0xfe, 0x1f, 0x2f, 0x26]);

        // mouse_TEst:S0: 2 left clicks + 64ms in OneShot mode
        let mt = compile_macro(
            &[
                MacroStep {
                    button: MouseButton::Left,
                    action: StepAction::Click,
                    delay_ms: 64,
                },
                MacroStep {
                    button: MouseButton::Left,
                    action: StepAction::Click,
                    delay_ms: 64,
                },
            ],
            TriggerMode::OneShot,
        )
        .unwrap();
        assert_eq!(
            mt,
            [
                0x01, 0x25, 0x40, 0x28, 0x01, 0x24, 0x40, 0x28, 0x01, 0x25, 0x40, 0x28, 0x01, 0x24,
                0x40, 0x28, 0x2f, 0x26
            ]
        );
    }

    #[test]
    fn test_long_delay_chaining() {
        let code = compile_macro(
            &[MacroStep {
                button: MouseButton::Left,
                action: StepAction::Press,
                delay_ms: 300,
            }],
            TriggerMode::OneShot,
        )
        .unwrap();
        // 300 = 255 (0xFF) + 45 (0x2D)
        assert_eq!(code, [0x01, 0x25, 0xff, 0x28, 0x2d, 0x28, 0x2f, 0x26]);
    }

    #[test]
    fn test_target_button_patching_and_detection() {
        let base_snap = DeviceSnapshot {
            jedec_id: [0x5e, 0x60, 0x13],
            mcu: BASE_MCU_TEMPLATE.to_vec(),
            spi: vec![0u8; SPI_REGION_LEN],
        };
        let code = compile_macro(
            &[MacroStep {
                button: MouseButton::Left,
                action: StepAction::Click,
                delay_ms: 64,
            }],
            TriggerMode::Toggle,
        )
        .unwrap();

        for target in TargetButton::ALL {
            let (mcu, _spi) =
                patch_snapshot_macro0(&base_snap, &code, TriggerMode::Toggle, target).unwrap();
            assert_eq!(mcu[OFF_LEFT_BTN..OFF_LEFT_BTN + 4], EXPECTED_LEFT_BTN);
            assert_eq!(detect_target_button(&mcu), target);
            // Ensure all other target buttons were restored to their native defaults
            for other in TargetButton::ALL {
                if other != target {
                    let off = other.mcu_offset();
                    assert_eq!(&mcu[off..off + 4], &other.default_bytes());
                }
            }
        }
    }
}
