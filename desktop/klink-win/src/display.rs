//! The extra screen for the phone as a second monitor (ADR-075): the signed Virtual Display Driver
//! (MIT, `display\` in the download), put in and taken out as an administrator, and its screen put on
//! the desktop only while a phone shows it, which any user may do.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DICD_GENERATE_ID, DIF_REGISTERDEVICE, DIF_REMOVE, DIUNINSTALLDRIVER_FLAGS, DiUninstallDriverW,
    GUID_DEVCLASS_DISPLAY, HDEVINFO, INSTALLFLAG_FORCE, SETUP_DI_GET_CLASS_DEVS_FLAGS, SP_DEVINFO_DATA,
    SPDRP_HARDWAREID, SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceRegistryPropertyW, SetupDiSetDeviceRegistryPropertyW, UpdateDriverForPlugAndPlayDevicesW,
};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Graphics::Gdi::{
    CDS_NORESET, CDS_TYPE, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICEW, DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION,
    ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsW,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RegDeleteTreeW};
use windows::Win32::UI::Shell::FOLDERID_ProgramFiles;
use windows::core::{HSTRING, PCWSTR, w};

use crate::screen::{MonitorInfo, monitors, real_pixels, secondary_monitor};

const HARDWARE_ID: &str = r"Root\MttVDD";
/// What Windows calls the driver's screens (the INF's DeviceName).
const NAME: &str = "Virtual Display Driver";
const INF: &str = "MttVDD.inf";
const FILES: [&str; 5] = [INF, "MttVDD.cat", "MttVDD.dll", "vdd_settings.xml", "LICENSE.txt"];
/// Where the driver looks for its settings folder.
const SETTINGS_KEY: &str = r"SOFTWARE\MikeTheTech\VirtualDisplayDriver";
const SIZE: (u32, u32) = (1920, 1080);

/// Only administrators can change this folder; the driver's settings are read from it.
fn home() -> Result<PathBuf, String> {
    crate::known_folder(&FOLDERID_ProgramFiles)
        .map(|p| p.join("Knit").join("display"))
        .ok_or_else(|| "no Program Files folder".into())
}

/// Whether Knit put the driver in. One that someone installed for another program is not Knit's to change.
pub fn on() -> bool {
    home().is_ok_and(|h| h.join(INF).is_file())
}

struct Devices(HDEVINFO);

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: this type owns its list.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn device_data() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() }
}

/// Whether a device's hardware ids (UTF-16, each ended by a zero) name the driver.
fn is_driver(ids: &[u8]) -> bool {
    let wide: Vec<u16> = ids.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&wide).split('\0').any(|id| id.eq_ignore_ascii_case(HARDWARE_ID))
}

/// Counts the driver's devices, and removes them when asked.
fn devices(remove: bool) -> Result<usize, String> {
    let mut found = 0;
    // SAFETY: the list lives until the end; `data` and `ids` are sized as Windows is told.
    unsafe {
        // Without DIGCF_PRESENT: also one that is switched off.
        let list = SetupDiGetClassDevsW(Some(&GUID_DEVCLASS_DISPLAY), PCWSTR::null(), None, SETUP_DI_GET_CLASS_DEVS_FLAGS(0))
            .map(Devices)
            .map_err(|e| format!("devices: {}", e.message()))?;
        let (mut i, mut data) = (0, device_data());
        while SetupDiEnumDeviceInfo(list.0, i, &mut data).is_ok() {
            i += 1;
            let mut ids = [0u8; 1024];
            let read = SetupDiGetDeviceRegistryPropertyW(list.0, &data, SPDRP_HARDWAREID, None, Some(&mut ids), None);
            if read.is_ok() && is_driver(&ids) {
                found += 1;
                if remove {
                    SetupDiCallClassInstaller(DIF_REMOVE, list.0, Some(&data))
                        .map_err(|e| format!("remove the screen: {}", e.message()))?;
                }
            }
        }
    }
    Ok(found)
}

fn install(home: &Path) -> Result<(), String> {
    let inf = HSTRING::from(home.join(INF).as_os_str());
    let id = HSTRING::from(HARDWARE_ID);
    // A list of ids: each ends with a zero, and so does the list.
    let ids: Vec<u8> = HARDWARE_ID.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
    // SAFETY: the strings and `data` outlive the calls; the list is freed by `Devices`.
    unsafe {
        let list = SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_DISPLAY), None)
            .map(Devices)
            .map_err(|e| format!("new device: {}", e.message()))?;
        let mut data = device_data();
        SetupDiCreateDeviceInfoW(list.0, w!("Display"), &GUID_DEVCLASS_DISPLAY, PCWSTR::null(), None, DICD_GENERATE_ID, Some(&mut data))
            .and_then(|()| SetupDiSetDeviceRegistryPropertyW(list.0, &mut data, SPDRP_HARDWAREID, Some(&ids)))
            .and_then(|()| SetupDiCallClassInstaller(DIF_REGISTERDEVICE, list.0, Some(&data)))
            .map_err(|e| format!("new device: {}", e.message()))?;
        // Windows shows who signed the driver and asks, unless that publisher is trusted already.
        UpdateDriverForPlugAndPlayDevicesW(None, &id, &inf, INSTALLFLAG_FORCE, None)
            .map_err(|e| format!("driver: {}", e.message()))
    }
}

fn turn_on(from: &Path) -> Result<(), String> {
    if !on() && devices(false)? > 0 {
        return Err("This computer has the Virtual Display Driver already. Knit uses its screen as it is.".into());
    }
    // An update or a half-done try: start again.
    turn_off()?;
    let home = home()?;
    let put = || -> Result<(), String> {
        std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
        for f in FILES {
            std::fs::copy(from.join("display").join(f), home.join(f)).map_err(|e| format!("{f}: {e}"))?;
        }
        crate::unlock::set_value(SETTINGS_KEY, w!("VDDPATH"), &home.to_string_lossy())?;
        install(&home)
    };
    if let Err(e) = put() {
        let _ = turn_off();
        return Err(e);
    }
    // Windows puts a new screen on the desktop by itself; it stays off until a phone shows it.
    if wait_for(Duration::from_secs(15), || adapter().is_some_and(|a| a.attached)) {
        detach();
    }
    Ok(())
}

fn turn_off() -> Result<(), String> {
    if !on() {
        return Ok(());
    }
    let home = home()?;
    devices(true)?;
    let inf = HSTRING::from(home.join(INF).as_os_str());
    // SAFETY: the strings outlive the calls.
    unsafe {
        // Out of Windows' driver store too. A failed install may have left nothing there.
        let _ = DiUninstallDriverW(None, &inf, DIUNINSTALLDRIVER_FLAGS(0), None);
        let r = RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(SETTINGS_KEY));
        if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
            return Err(format!("registry: {}", r.to_hresult().message()));
        }
    }
    std::fs::remove_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    // Only when the lock screen add-on is not in it.
    let _ = home.parent().map(std::fs::remove_dir);
    Ok(())
}

/// Puts the driver in or takes it out, asking for administrator rights when this process has none:
/// this program then runs again with `args`, which must lead back here.
pub fn set(on: bool, args: &str) -> Result<(), String> {
    if crate::unlock::is_admin() {
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        return if on { turn_on(me.parent().unwrap_or(Path::new("."))) } else { turn_off() };
    }
    if on && !self::on() && devices(false)? > 0 {
        return Err("This computer has the Virtual Display Driver already. Knit uses its screen as it is.".into());
    }
    // Shown: Windows' own question about the driver would start hidden with a hidden program.
    crate::unlock::run_as_admin(args, true)?;
    if self::on() == on {
        Ok(())
    } else {
        Err(format!("Windows did not take the change. In an administrator's terminal, klink {args} says why."))
    }
}

struct Adapter {
    /// `\\.\DISPLAY5`
    name: [u16; 32],
    attached: bool,
}

/// The driver's screen, on the desktop or not.
fn adapter() -> Option<Adapter> {
    let mut found: Option<Adapter> = None;
    for i in 0.. {
        let mut d = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: `d` says its own size.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut d, 0) }.as_bool() {
            break;
        }
        let name = String::from_utf16_lossy(&d.DeviceString);
        if name.trim_end_matches('\0') != NAME {
            continue;
        }
        let attached = d.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP);
        if attached || found.is_none() {
            found = Some(Adapter { name: d.DeviceName, attached });
        }
        if attached {
            break;
        }
    }
    found
}

fn mode() -> DEVMODEW {
    DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() }
}

/// Where a screen is on the desktop, in real pixels.
fn place(a: &Adapter) -> Option<MonitorInfo> {
    let mut m = mode();
    // SAFETY: the name ends with a zero and `m` says its size; the position is what a display has in the union.
    let (ok, at) = unsafe {
        let ok = EnumDisplaySettingsW(PCWSTR(a.name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut m).as_bool();
        (ok, m.Anonymous1.Anonymous2.dmPosition)
    };
    (ok && m.dmPelsWidth > 0 && m.dmPelsHeight > 0).then_some(MonitorInfo {
        x: at.x,
        y: at.y,
        width: m.dmPelsWidth,
        height: m.dmPelsHeight,
        primary: false,
    })
}

/// Gives a screen this place on the desktop; no size takes it off.
fn change(a: &Adapter, (x, y): (i32, i32), (w, h): (u32, u32)) -> bool {
    let mut m = mode();
    m.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
    (m.dmPelsWidth, m.dmPelsHeight) = (w, h);
    m.Anonymous1.Anonymous2.dmPosition = windows::Win32::Foundation::POINTL { x, y };
    // SAFETY: the name ends with a zero, `m` outlives the call; the second call applies the first.
    unsafe {
        ChangeDisplaySettingsExW(PCWSTR(a.name.as_ptr()), Some(&m), None, CDS_UPDATEREGISTRY | CDS_NORESET, None) == DISP_CHANGE_SUCCESSFUL
            && ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) == DISP_CHANGE_SUCCESSFUL
    }
}

fn detach() {
    if let Some(a) = adapter().filter(|a| a.attached) {
        change(&a, (0, 0), (0, 0));
    }
}

fn wait_for(most: Duration, ready: impl Fn() -> bool) -> bool {
    let until = Instant::now() + most;
    while !ready() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

/// One phone at a time: the next waits until the screen of the last is gone.
static BUSY: Mutex<()> = Mutex::new(());

/// A screen to show on a phone. Knit's own leaves the desktop when this is dropped, and Windows
/// moves the windows on it back.
pub struct Screen {
    pub at: MonitorInfo,
    own: bool,
    _busy: MutexGuard<'static, ()>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        if self.own {
            detach();
        }
    }
}

/// Knit's extra screen, or without it the computer's second display.
pub fn open() -> Result<Screen, String> {
    let busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    real_pixels();
    if !on() {
        let at = secondary_monitor()
            .ok_or("Turn on Second monitor in Knit's settings on the computer.")?;
        return Ok(Screen { at, own: false, _busy: busy });
    }
    let gone = "The extra screen did not come up. Restart the computer and try again.";
    let a = adapter().ok_or(gone)?;
    if !a.attached {
        // shortcut: always right of the others and 1920x1080 at first; remember what the user changes if they ask.
        let right = monitors().iter().map(|m| m.x + m.width as i32).max().unwrap_or(0);
        let top = monitors().iter().find(|m| m.primary).map_or(0, |m| m.y);
        if !change(&a, (right, top), SIZE) {
            return Err(gone.into());
        }
    }
    // From here on, giving up takes the screen away again.
    let mut screen = Screen { at: MonitorInfo { x: 0, y: 0, width: 0, height: 0, primary: false }, own: true, _busy: busy };
    wait_for(Duration::from_secs(5), || adapter().is_some_and(|a| a.attached && place(&a).is_some()));
    screen.at = adapter().filter(|a| a.attached).and_then(|a| place(&a)).ok_or(gone)?;
    Ok(screen)
}

/// Takes Knit's screen off the desktop when a klink that ended suddenly left it there.
pub fn tidy() {
    let _busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    if on() {
        detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_driver_by_its_id() {
        let ids = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        assert!(is_driver(&ids("ROOT\\mttvdd\0\0")));
        assert!(is_driver(&ids("Other\0Root\\MttVDD\0\0\0\0")));
        assert!(!is_driver(&ids("Root\\MttVDD2\0\0")));
        assert!(!is_driver(&[]));
    }

    /// Needs the driver: run by e2e/display.ps1.
    #[test]
    #[ignore = "changes this computer's screens"]
    fn the_extra_screen_comes_and_goes() {
        assert!(on(), "klink display on first");
        assert!(adapter().is_some_and(|a| !a.attached), "off the desktop until it is needed");
        for _ in 0..2 {
            let screen = open().unwrap();
            println!("{:?}", screen.at);
            assert!(monitors().contains(&screen.at));
            let mut capture = crate::screen::RegionCapture::new(screen.at.x, screen.at.y, screen.at.width, screen.at.height).unwrap();
            let (w, h) = capture.size();
            match crate::video::Encoder::new(w, h, 30) {
                Ok(mut e) => assert!((0..30).map(|_| e.encode(capture.grab()).unwrap().len()).sum::<usize>() > 0),
                // Windows Server comes without Media Foundation.
                Err(why) => println!("not encoded: {why}"),
            }
            drop(screen);
            assert!(wait_for(Duration::from_secs(5), || adapter().is_some_and(|a| !a.attached)));
        }
    }
}
