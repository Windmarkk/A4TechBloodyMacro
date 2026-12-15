use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

pub const BLOODY_VID: u16 = 0x09da;
pub const BLOODY_W90_PID: u16 = 0x105c;
pub const REPORT_LEN: usize = 64;

// Linux hidraw ioctls: _IOC(_IOC_WRITE|_IOC_READ, 'H', 0x06/0x07, len)
const HIDIOCSFEATURE_64: u64 = (3u64 << 30) | ((REPORT_LEN as u64) << 16) | ((b'H' as u64) << 8) | 0x06;
const HIDIOCGFEATURE_64: u64 = (3u64 << 30) | ((REPORT_LEN as u64) << 16) | ((b'H' as u64) << 8) | 0x07;

extern "C" {
    fn ioctl(fd: i32, request: u64, ...) -> i32;
}

#[derive(Debug, Clone)]
pub struct HidDeviceInfo {
    pub path: PathBuf,
    #[allow(dead_code)]
    pub name: String,
    #[allow(dead_code)]
    pub phys: String,
    pub interface: Option<u8>,
}

pub struct HidrawDevice {
    file: File,
    pub info: HidDeviceInfo,
}

impl HidrawDevice {
    /// Find Bloody W90 (09da:105c) Interface 2 hidraw node.
    pub fn find_bloody_w90() -> io::Result<Option<HidDeviceInfo>> {
        let mut candidates = Vec::new();
        let entries = match fs::read_dir("/sys/class/hidraw") {
            Ok(e) => e,
            Err(e) => return Err(e),
        };

        for entry in entries.flatten() {
            let fname = entry.file_name();
            let fname_str = fname.to_string_lossy().to_string();
            if !fname_str.starts_with("hidraw") {
                continue;
            }
            let sys_dev = entry.path().join("device");
            let uevent = match fs::read_to_string(sys_dev.join("uevent")) {
                Ok(s) => s,
                Err(_) => continue,
            };

            let mut hid_id_match = false;
            let mut hid_name = String::new();
            let mut hid_phys = String::new();

            for line in uevent.lines() {
                if let Some(val) = line.strip_prefix("HID_ID=") {
                    // Format: BUS:VID:PID (8 hex digits each), e.g. 0003:000009DA:0000105C
                    let parts: Vec<&str> = val.split(':').collect();
                    if parts.len() == 3 {
                        let vid = u16::from_str_radix(parts[1], 16).ok();
                        let pid = u16::from_str_radix(parts[2], 16).ok();
                        if vid == Some(BLOODY_VID) && pid == Some(BLOODY_W90_PID) {
                            hid_id_match = true;
                        }
                    }
                } else if let Some(val) = line.strip_prefix("HID_NAME=") {
                    hid_name = val.to_string();
                } else if let Some(val) = line.strip_prefix("HID_PHYS=") {
                    hid_phys = val.to_string();
                }
            }

            if !hid_id_match {
                continue;
            }

            // Determine USB interface number from sysfs parent or HID_PHYS (/input2)
            let mut iface: Option<u8> = None;
            if let Ok(canon) = fs::canonicalize(&sys_dev) {
                if let Some(parent) = canon.parent() {
                    if let Ok(s) = fs::read_to_string(parent.join("bInterfaceNumber")) {
                        iface = u8::from_str_radix(s.trim(), 16).ok();
                    }
                }
            }
            if iface.is_none() {
                if let Some(idx_str) = hid_phys.rsplit("/input").next() {
                    iface = idx_str.parse::<u8>().ok();
                }
            }

            let info = HidDeviceInfo {
                path: PathBuf::from("/dev").join(&fname_str),
                name: hid_name,
                phys: hid_phys,
                interface: iface,
            };

            if iface == Some(2) {
                return Ok(Some(info));
            }
            candidates.push(info);
        }

        // If interface 2 wasn't explicitly identified, return the last candidate (usually highest input)
        candidates.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(candidates.pop())
    }

    pub fn open_bloody_w90() -> Result<Self, String> {
        let info = Self::find_bloody_w90()
            .map_err(|e| format!("sysfs okuma hatası: {e}"))?
            .ok_or_else(|| {
                "Bloody W90 (09da:105c, Interface 2) bulunamadı. VM passthrough kapalı ve fare bağlı mı?"
                    .to_string()
            })?;

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&info.path)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::PermissionDenied {
                    format!(
                        "{} açılırken izin reddedildi (Permission denied). Aşağıdaki udev kuralını ekleyip fareyi çıkarıp takın veya sudo ile deneyin.",
                        info.path.display()
                    )
                } else {
                    format!("{} açılamadı: {e}", info.path.display())
                }
            })?;

        Ok(Self { file, info })
    }

    /// Send 64-byte HID Feature Report (Report ID in buf[0] = 0x07).
    pub fn send_feature_report(&self, report: &[u8; REPORT_LEN]) -> Result<(), String> {
        let mut buf = *report;
        let ret = unsafe { ioctl(self.file.as_raw_fd(), HIDIOCSFEATURE_64, buf.as_mut_ptr()) };
        if ret < 0 {
            let err = io::Error::last_os_error();
            return Err(format!("HIDIOCSFEATURE hatası (cmd=0x{:02x}): {err}", report[1]));
        }
        Ok(())
    }

    /// Receive 64-byte HID Feature Report (Report ID 0x07).
    pub fn get_feature_report(&self, report_id: u8) -> Result<[u8; REPORT_LEN], String> {
        let mut buf = [0u8; REPORT_LEN];
        buf[0] = report_id;
        let ret = unsafe { ioctl(self.file.as_raw_fd(), HIDIOCGFEATURE_64, buf.as_mut_ptr()) };
        if ret < 0 {
            let err = io::Error::last_os_error();
            return Err(format!("HIDIOCGFEATURE hatası: {err}"));
        }
        Ok(buf)
    }

    /// Send a feature report and immediately read the 64-byte response.
    pub fn exchange(&self, report: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
        self.send_feature_report(report)?;
        self.get_feature_report(report[0])
    }
}
