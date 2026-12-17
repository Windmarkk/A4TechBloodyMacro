mod hid;
mod protocol;

use eframe::egui;
use hid::{HidDeviceInfo, HidrawDevice};
use protocol::{
    compile_macro, compute_checksum, decompile_macro0, disassemble_macro, patch_snapshot_macro0,
    read_device_snapshot, save_backup, write_device_config, DeviceSnapshot, Lang, MacroStep,
    MouseButton, StepAction, TargetButton, TriggerMode,
};
use std::path::PathBuf;

const UDEV_RULE: &str =
    r#"SUBSYSTEM=="hidraw", ATTRS{idVendor}=="09da", ATTRS{idProduct}=="105c", MODE="0666""#;

struct BloodyApp {
    lang: Lang,
    device_info: Option<HidDeviceInfo>,
    snapshot: Option<DeviceSnapshot>,
    target_button: TargetButton,
    trigger_mode: TriggerMode,
    steps: Vec<MacroStep>,
    default_action: StepAction,
    default_delay_ms: u32,
    status_msg: String,
    status_is_error: bool,
    backed_up: bool,
    show_udev_help: bool,
}

impl Default for BloodyApp {
    fn default() -> Self {
        let mut app = Self {
            lang: Lang::En,
            device_info: None,
            snapshot: None,
            target_button: TargetButton::Mouse4,
            trigger_mode: TriggerMode::Toggle,
            steps: vec![MacroStep {
                button: MouseButton::Left,
                action: StepAction::Click,
                delay_ms: 64,
            }],
            default_action: StepAction::Click,
            default_delay_ms: 64,
            status_msg: "Ready. Click 'Read from Mouse' to begin.".to_string(),
            status_is_error: false,
            backed_up: false,
            show_udev_help: false,
        };
        app.refresh_device();
        app
    }
}

impl BloodyApp {
    fn tr<'a>(&self, en: &'a str, tr: &'a str) -> &'a str {
        match self.lang {
            Lang::En => en,
            Lang::Tr => tr,
        }
    }

    fn set_ok(&mut self, msg: impl Into<String>) {
        self.status_msg = msg.into();
        self.status_is_error = false;
    }

    fn set_err(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        if m.contains("izin reddedildi") || m.contains("Permission denied") {
            self.show_udev_help = true;
        }
        self.status_msg = m;
        self.status_is_error = true;
    }

    fn refresh_device(&mut self) {
        match HidrawDevice::find_bloody_w90() {
            Ok(Some(info)) => {
                let p = info.path.display().to_string();
                let iface = info
                    .interface
                    .map(|i| format!("Interface {i}"))
                    .unwrap_or_else(|| "Interface ?".to_string());
                self.device_info = Some(info);
                let msg = match self.lang {
                    Lang::En => format!("Bloody W90 detected: {p} ({iface})"),
                    Lang::Tr => format!("Bloody W90 algılandı: {p} ({iface})"),
                };
                self.set_ok(msg);
            }
            Ok(None) => {
                self.device_info = None;
                let msg = self
                    .tr(
                        "Bloody W90 (09da:105c) not found. Check USB connection / VM passthrough.",
                        "Bloody W90 (09da:105c) bulunamadı. VM passthrough kapalı ve fare bağlı mı?",
                    )
                    .to_string();
                self.set_err(msg);
            }
            Err(e) => {
                self.device_info = None;
                let msg = match self.lang {
                    Lang::En => format!("Device scan error: {e}"),
                    Lang::Tr => format!("Aygıt tarama hatası: {e}"),
                };
                self.set_err(msg);
            }
        }
    }

    fn read_from_mouse(&mut self) {
        let dev = match HidrawDevice::open_bloody_w90() {
            Ok(d) => d,
            Err(e) => {
                self.set_err(e);
                return;
            }
        };
        self.device_info = Some(dev.info.clone());

        match read_device_snapshot(&dev) {
            Ok(snap) => {
                let stored_csum = u32::from_le_bytes(snap.mcu[4..8].try_into().unwrap_or([0; 4]));
                let calc_csum = compute_checksum(&snap.mcu, &snap.spi);
                let csum_ok = stored_csum == calc_csum;

                let (target, mode, steps) = decompile_macro0(&snap);
                self.target_button = target;
                self.trigger_mode = mode;
                if !steps.is_empty() {
                    self.steps = steps;
                }

                let jedec = snap.jedec_id;
                let tgt_lbl = target.short_label(self.lang);
                self.snapshot = Some(snap);
                let msg = match self.lang {
                    Lang::En => format!(
                        "Read complete! Target: {tgt_lbl} | SPI JEDEC: {:02x} {:02x} {:02x} | Checksum: 0x{:08x} ({})",
                        jedec[0],
                        jedec[1],
                        jedec[2],
                        stored_csum,
                        if csum_ok { "VERIFIED" } else { "MISMATCH" }
                    ),
                    Lang::Tr => format!(
                        "Fareden okundu! Hedef: {tgt_lbl} | SPI JEDEC: {:02x} {:02x} {:02x} | Checksum: 0x{:08x} ({})",
                        jedec[0],
                        jedec[1],
                        jedec[2],
                        stored_csum,
                        if csum_ok { "DOĞRULANDI" } else { "FARKLI" }
                    ),
                };
                self.set_ok(msg);
            }
            Err(e) => {
                let msg = match self.lang {
                    Lang::En => format!("Read error: {e}"),
                    Lang::Tr => format!("Okuma hatası: {e}"),
                };
                self.set_err(msg);
            }
        }
    }

    fn backup_now(&mut self) {
        let Some(snap) = &self.snapshot else {
            let msg = self
                .tr(
                    "Read from the mouse first before taking a backup.",
                    "Önce 'Fareden Oku' ile mevcut belleği okuyun.",
                )
                .to_string();
            self.set_err(msg);
            return;
        };
        let dir = PathBuf::from("backups");
        match save_backup(snap, &dir) {
            Ok(()) => {
                self.backed_up = true;
                let msg = self
                    .tr(
                        "Backup saved: ./backups/mcu_e200.bin and ./backups/spi_40000.bin",
                        "Yedek kaydedildi: ./backups/mcu_e200.bin ve ./backups/spi_40000.bin",
                    )
                    .to_string();
                self.set_ok(msg);
            }
            Err(e) => self.set_err(e),
        }
    }

    fn flash_to_mouse(&mut self) {
        let bytecode = match compile_macro(&self.steps, self.trigger_mode) {
            Ok(b) => b,
            Err(e) => {
                self.set_err(e);
                return;
            }
        };

        let dev = match HidrawDevice::open_bloody_w90() {
            Ok(d) => d,
            Err(e) => {
                self.set_err(e);
                return;
            }
        };

        // Always ensure we have a fresh snapshot from the mouse before patching
        if self.snapshot.is_none() {
            match read_device_snapshot(&dev) {
                Ok(snap) => self.snapshot = Some(snap),
                Err(e) => {
                    let msg = match self.lang {
                        Lang::En => format!("Pre-flash read failed: {e}"),
                        Lang::Tr => format!("Yazma öncesi okuma başarısız: {e}"),
                    };
                    self.set_err(msg);
                    return;
                }
            }
        }

        let snap = self.snapshot.as_ref().unwrap();

        // Auto-backup before first write
        if !self.backed_up {
            let _ = save_backup(snap, &PathBuf::from("backups"));
            self.backed_up = true;
        }

        let (new_mcu, new_spi) =
            match patch_snapshot_macro0(snap, &bytecode, self.trigger_mode, self.target_button) {
                Ok(pair) => pair,
                Err(e) => {
                    let msg = match self.lang {
                        Lang::En => format!("Patch error: {e}"),
                        Lang::Tr => format!("Yama hatası: {e}"),
                    };
                    self.set_err(msg);
                    return;
                }
            };

        match write_device_config(&dev, &new_mcu, &new_spi) {
            Ok(()) => {
                let new_csum = u32::from_le_bytes(new_mcu[4..8].try_into().unwrap_or([0; 4]));
                let tgt_lbl = self.target_button.short_label(self.lang);
                self.snapshot = Some(DeviceSnapshot {
                    jedec_id: snap.jedec_id,
                    mcu: new_mcu,
                    spi: new_spi,
                });
                let msg = match self.lang {
                    Lang::En => format!(
                        "Flashed successfully! ({tgt_lbl}, {} bytes, Checksum: 0x{:08x}) — Ready to test.",
                        bytecode.len(),
                        new_csum
                    ),
                    Lang::Tr => format!(
                        "Başarıyla fareye yazıldı! ({tgt_lbl}, {} byte, Checksum: 0x{:08x}) — {tgt_lbl} tuşunu test edebilirsiniz.",
                        bytecode.len(),
                        new_csum
                    ),
                };
                self.set_ok(msg);
            }
            Err(e) => {
                let msg = match self.lang {
                    Lang::En => format!("Flash error: {e}"),
                    Lang::Tr => format!("Yazma hatası: {e}"),
                };
                self.set_err(msg);
            }
        }
    }
}

impl eframe::App for BloodyApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let lang = self.lang;

        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading(self.tr(
                    "Bloody W90 Linux Macro Programmer",
                    "Bloody W90 Linux Makro Programlayıcı",
                ));
                ui.separator();
                if let Some(info) = &self.device_info {
                    ui.colored_label(
                        egui::Color32::from_rgb(100, 220, 120),
                        format!(
                            "● {} ({})",
                            self.tr("Connected", "Bağlı"),
                            info.path.display()
                        ),
                    );
                } else {
                    ui.colored_label(
                        egui::Color32::from_rgb(240, 100, 100),
                        format!("● {}", self.tr("Disconnected", "Bağlı Değil")),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // EN / TR language switcher
                    ui.selectable_value(&mut self.lang, Lang::Tr, "TR");
                    ui.selectable_value(&mut self.lang, Lang::En, "EN");
                    ui.separator();

                    if ui.button(self.tr("💾 Backup", "💾 Yedek Al")).clicked() {
                        self.backup_now();
                    }
                    if ui
                        .button(self.tr("📥 Read from Mouse", "📥 Fareden Oku"))
                        .clicked()
                    {
                        self.read_from_mouse();
                    }
                    if ui.button(self.tr("🔄 Refresh", "🔄 Yenile")).clicked() {
                        self.refresh_device();
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.add_space(4.0);
            let color = if self.status_is_error {
                egui::Color32::from_rgb(255, 110, 110)
            } else {
                egui::Color32::from_rgb(130, 230, 150)
            };
            ui.colored_label(color, &self.status_msg);

            if self.show_udev_help {
                ui.separator();
                ui.label(self.tr(
                    "Run this in a terminal to grant hidraw permission, then replug the mouse:",
                    "Linux udev izni için terminalde şu komutu çalıştırıp fareyi çıkarıp takın:",
                ));
                let cmd = format!(
                    "echo '{UDEV_RULE}' | sudo tee /etc/udev/rules.d/99-bloody-w90.rules && sudo udevadm control --reload-rules && sudo udevadm trigger"
                );
                ui.horizontal(|ui| {
                    let mut tmp = cmd.clone();
                    ui.add(
                        egui::TextEdit::singleline(&mut tmp)
                            .desired_width(ui.available_width() - 90.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    if ui.button(self.tr("Copy", "Kopyala")).clicked() {
                        ui.output_mut(|o| o.copied_text = cmd);
                    }
                });
            }
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.columns(2, |cols| {
                // LEFT COLUMN: Macro Editor
                cols[0].group(|ui| {
                    ui.heading(self.tr(
                        "1. Target Button & Trigger Mode",
                        "1. Hedef Tuş & Tetikleme Modu",
                    ));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(self.tr("Target Button:", "Hedef Tuş:"));
                        for btn in TargetButton::ALL {
                            ui.selectable_value(&mut self.target_button, btn, btn.label(lang));
                        }
                    });
                    ui.add_space(4.0);
                    ui.radio_value(
                        &mut self.trigger_mode,
                        TriggerMode::Toggle,
                        TriggerMode::Toggle.label(lang),
                    );
                    ui.radio_value(
                        &mut self.trigger_mode,
                        TriggerMode::HoldToLoop,
                        TriggerMode::HoldToLoop.label(lang),
                    );
                    ui.radio_value(
                        &mut self.trigger_mode,
                        TriggerMode::OneShot,
                        TriggerMode::OneShot.label(lang),
                    );
                });

                cols[0].add_space(8.0);

                cols[0].group(|ui| {
                    ui.heading(self.tr("2. Quick Add Step", "2. Hızlı Adım Ekle"));
                    ui.horizontal(|ui| {
                        ui.label(self.tr("Action:", "Aksiyon:"));
                        egui::ComboBox::from_id_source("default_action")
                            .selected_text(self.default_action.label(lang))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.default_action,
                                    StepAction::Click,
                                    StepAction::Click.label(lang),
                                );
                                ui.selectable_value(
                                    &mut self.default_action,
                                    StepAction::Press,
                                    StepAction::Press.label(lang),
                                );
                                ui.selectable_value(
                                    &mut self.default_action,
                                    StepAction::Release,
                                    StepAction::Release.label(lang),
                                );
                            });
                        ui.label(self.tr("Delay (ms):", "Gecikme (ms):"));
                        ui.add(
                            egui::DragValue::new(&mut self.default_delay_ms)
                                .clamp_range(25..=5000)
                                .speed(1.0),
                        )
                        .on_hover_text(self.tr(
                            "Stable minimum delay for Bloody W90 hardware: 25 ms",
                            "Bloody W90 donanımı için kararlı minimum gecikme: 25 ms",
                        ));
                    });

                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for btn in MouseButton::ALL {
                            if ui.button(format!("+ {}", btn.label(lang))).clicked() {
                                self.steps.push(MacroStep {
                                    button: btn,
                                    action: self.default_action,
                                    delay_ms: self.default_delay_ms,
                                });
                            }
                        }
                    });
                });

                cols[0].add_space(8.0);

                cols[0].group(|ui| {
                    ui.horizontal(|ui| {
                        ui.heading(match lang {
                            Lang::En => format!("3. Macro Steps ({})", self.steps.len()),
                            Lang::Tr => format!("3. Makro Adımları ({})", self.steps.len()),
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(self.tr("🗑 Clear", "🗑 Temizle")).clicked() {
                                self.steps.clear();
                            }
                        });
                    });

                    let mut remove_idx: Option<usize> = None;
                    let mut move_up: Option<usize> = None;
                    let mut move_down: Option<usize> = None;
                    let total = self.steps.len();

                    egui::ScrollArea::vertical()
                        .id_source("steps_scroll")
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for (i, step) in self.steps.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.monospace(format!("{:02}.", i + 1));

                                    egui::ComboBox::from_id_source(("btn", i))
                                        .width(120.0)
                                        .selected_text(step.button.label(lang))
                                        .show_ui(ui, |ui| {
                                            for b in MouseButton::ALL {
                                                ui.selectable_value(
                                                    &mut step.button,
                                                    b,
                                                    b.label(lang),
                                                );
                                            }
                                        });

                                    egui::ComboBox::from_id_source(("act", i))
                                        .width(115.0)
                                        .selected_text(step.action.label(lang))
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut step.action,
                                                StepAction::Click,
                                                StepAction::Click.label(lang),
                                            );
                                            ui.selectable_value(
                                                &mut step.action,
                                                StepAction::Press,
                                                StepAction::Press.label(lang),
                                            );
                                            ui.selectable_value(
                                                &mut step.action,
                                                StepAction::Release,
                                                StepAction::Release.label(lang),
                                            );
                                        });

                                    ui.add(
                                        egui::DragValue::new(&mut step.delay_ms)
                                            .clamp_range(25..=5000)
                                            .suffix(" ms"),
                                    )
                                    .on_hover_text(match lang {
                                        Lang::En => "Stable minimum: 25 ms",
                                        Lang::Tr => "Kararlı minimum: 25 ms",
                                    });

                                    if ui.add_enabled(i > 0, egui::Button::new("⬆")).clicked() {
                                        move_up = Some(i);
                                    }
                                    if ui
                                        .add_enabled(i + 1 < total, egui::Button::new("⬇"))
                                        .clicked()
                                    {
                                        move_down = Some(i);
                                    }
                                    if ui.button("✖").clicked() {
                                        remove_idx = Some(i);
                                    }
                                });
                            }
                        });

                    if let Some(i) = move_up {
                        self.steps.swap(i - 1, i);
                    } else if let Some(i) = move_down {
                        self.steps.swap(i, i + 1);
                    } else if let Some(i) = remove_idx {
                        self.steps.remove(i);
                    }
                });

                // RIGHT COLUMN: Bytecode Preview & Flash
                cols[1].group(|ui| {
                    ui.heading(self.tr(
                        "Bytecode Preview (SPI @ 0x40000)",
                        "Bytecode Önizleme (SPI @ 0x40000)",
                    ));
                    match compile_macro(&self.steps, self.trigger_mode) {
                        Ok(code) => {
                            ui.label(match lang {
                                Lang::En => format!(
                                    "Size: {} bytes ({} instructions)",
                                    code.len(),
                                    code.len() / 2
                                ),
                                Lang::Tr => format!(
                                    "Boyut: {} byte ({} komut)",
                                    code.len(),
                                    code.len() / 2
                                ),
                            });
                            let mut text = disassemble_macro(&code, lang);
                            egui::ScrollArea::vertical()
                                .id_source("bytecode_scroll")
                                .max_height(300.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(&mut text)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(f32::INFINITY)
                                            .interactive(false),
                                    );
                                });
                        }
                        Err(e) => {
                            ui.colored_label(egui::Color32::from_rgb(255, 130, 130), e);
                        }
                    }
                });

                cols[1].add_space(12.0);

                cols[1].group(|ui| {
                    ui.heading(self.tr(
                        "Flash to Mouse (512 KB SPI Flash)",
                        "Fareye Yazma (512 KB SPI Flash)",
                    ));
                    if let Some(snap) = &self.snapshot {
                        ui.label(match lang {
                            Lang::En => format!(
                                "Memory ready — SPI Flash JEDEC: {:02x} {:02x} {:02x} (Backup: {})",
                                snap.jedec_id[0],
                                snap.jedec_id[1],
                                snap.jedec_id[2],
                                if self.backed_up {
                                    "Saved"
                                } else {
                                    "Auto-saved on write"
                                }
                            ),
                            Lang::Tr => format!(
                                "Bellek hazır — SPI Flash JEDEC: {:02x} {:02x} {:02x} (Yedek: {})",
                                snap.jedec_id[0],
                                snap.jedec_id[1],
                                snap.jedec_id[2],
                                if self.backed_up {
                                    "Alındı"
                                } else {
                                    "Yazarken otomatik alınır"
                                }
                            ),
                        });
                    } else {
                        ui.label(self.tr(
                            "Note: On first write, existing memory is automatically read and backed up to ./backups/.",
                            "Not: İlk yazmada önce farenin mevcut belleği okunup ./backups altına yedeklenir.",
                        ));
                    }
                    ui.add_space(8.0);
                    let flash_label = match lang {
                        Lang::En => format!(
                            "⚡ Flash to Mouse ({})",
                            self.target_button.short_label(lang)
                        ),
                        Lang::Tr => format!(
                            "⚡ Fareye Yaz ({})",
                            self.target_button.short_label(lang)
                        ),
                    };
                    let btn = egui::Button::new(
                        egui::RichText::new(flash_label).size(18.0).strong(),
                    )
                    .min_size(egui::vec2(ui.available_width(), 44.0))
                    .fill(egui::Color32::from_rgb(35, 115, 70));

                    if ui.add(btn).clicked() {
                        self.flash_to_mouse();
                    }
                });
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 620.0])
            .with_min_inner_size([860.0, 520.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Bloody W90 Linux Macro Programmer",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Box::new(BloodyApp::default())
        }),
    )
}
