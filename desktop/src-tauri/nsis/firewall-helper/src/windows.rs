use crate::rules::{self, Action, Result, Rule, Store};
use ::windows::{
    core::{w, BSTR, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE, VARIANT_FALSE, VARIANT_TRUE, WAIT_OBJECT_0},
        NetworkManagement::WindowsFirewall::{
            INetFwPolicy2, INetFwRule, INetFwRules, NetFwPolicy2, NetFwRule, NET_FW_ACTION_ALLOW,
            NET_FW_RULE_DIR_IN,
        },
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                COINIT_APARTMENTTHREADED,
            },
            Threading::{
                GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject,
                INFINITE,
            },
        },
        UI::{
            Shell::{
                ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
                SHELLEXECUTEINFOW,
            },
            WindowsAndMessaging::SW_HIDE,
        },
    },
};
use std::{ffi::OsStr, mem::size_of, os::windows::ffi::OsStrExt, path::Path};

fn error(context: &str, err: ::windows::core::Error) -> String {
    format!("{context}: {err}")
}

struct ComApartment;
impl ComApartment {
    fn new() -> Result<Self> {
        // A fresh, single-threaded helper process owns this COM apartment.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }
            .map_err(|e| error("Initialize firewall API", e))?;
        Ok(Self)
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub struct Firewall(INetFwRules);
impl Firewall {
    fn new() -> Result<Self> {
        let policy: INetFwPolicy2 =
            unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| error("Open firewall policy", e))?;
        Ok(Self(
            unsafe { policy.Rules() }.map_err(|e| error("Read firewall rules", e))?,
        ))
    }

    fn item(&self, name: &str) -> Result<Option<INetFwRule>> {
        match unsafe { self.0.Item(&BSTR::from(name)) } {
            Ok(rule) => Ok(Some(rule)),
            // INetFwRules::Item documents HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND).
            // Access/policy/COM failures must not be mistaken for a missing rule.
            Err(e) if e.code().0 as u32 == 0x80070002 => Ok(None),
            Err(e) => Err(error("Query named firewall rule", e)),
        }
    }

    fn create(rule: &Rule) -> ::windows::core::Result<INetFwRule> {
        unsafe {
            let native: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
            native.SetName(&BSTR::from(&rule.name))?;
            native.SetDescription(&BSTR::from("Plenum local-network access: this executable, Private networks and LocalSubnet only."))?;
            native.SetGrouping(&BSTR::from("Plenum LAN access"))?;
            native.SetApplicationName(&BSTR::from(&rule.program))?;
            // Protocol must be set before port properties in the firewall API.
            native.SetProtocol(rule.protocol)?;
            native.SetLocalPorts(&BSTR::from(&rule.local_ports))?;
            native.SetRemotePorts(&BSTR::from(&rule.remote_ports))?;
            native.SetLocalAddresses(&BSTR::from(&rule.local_addresses))?;
            native.SetRemoteAddresses(&BSTR::from(&rule.remote_addresses))?;
            native.SetProfiles(rule.profiles)?;
            native.SetDirection(NET_FW_RULE_DIR_IN)?;
            native.SetAction(NET_FW_ACTION_ALLOW)?;
            native.SetInterfaceTypes(&BSTR::from("All"))?;
            native.SetEdgeTraversal(VARIANT_FALSE)?;
            native.SetEnabled(VARIANT_TRUE)?;
            Ok(native)
        }
    }
}

impl Store for Firewall {
    fn get(&self, name: &str) -> Result<Option<Rule>> {
        let Some(native) = self.item(name)? else {
            return Ok(None);
        };
        let read = || -> ::windows::core::Result<Rule> {
            unsafe {
                let protocol = native.Protocol()?;
                let has_ports = protocol == 6 || protocol == 17;
                Ok(Rule {
                    name: native.Name()?.to_string(),
                    program: native.ApplicationName()?.to_string(),
                    protocol,
                    local_ports: if has_ports {
                        native.LocalPorts()?.to_string()
                    } else {
                        String::new()
                    },
                    remote_ports: if has_ports {
                        native.RemotePorts()?.to_string()
                    } else {
                        String::new()
                    },
                    local_addresses: native.LocalAddresses()?.to_string(),
                    remote_addresses: native.RemoteAddresses()?.to_string(),
                    profiles: native.Profiles()?,
                    enabled: native.Enabled()?.0 != 0,
                    inbound: native.Direction()? == NET_FW_RULE_DIR_IN,
                    allow: native.Action()? == NET_FW_ACTION_ALLOW,
                    edge_traversal: native.EdgeTraversal()?.0 != 0,
                    service: native.ServiceName()?.to_string(),
                    interface_types: native.InterfaceTypes()?.to_string(),
                })
            }
        };
        read()
            .map(Some)
            .map_err(|e| error("Read firewall rule properties", e))
    }

    fn put(&mut self, rule: &Rule) -> Result<()> {
        let replacement = Self::create(rule).map_err(|e| error("Prepare firewall rule", e))?;
        let previous = self.item(&rule.name)?;
        if let Some(ref previous) = previous {
            let program = unsafe { previous.ApplicationName() }
                .map_err(|e| error("Verify rule ownership", e))?;
            if !rules::same_program(&program.to_string(), &rule.program) {
                return Err("Firewall rule ownership changed during setup.".into());
            }
            self.remove(&rule.name, &rule.program)?;
        }
        if let Err(e) = unsafe { self.0.Add(&replacement) } {
            // Best-effort restoration of the original COM object if repair fails.
            // NSIS is not a transactional installer; still return failure.
            if let Some(previous) = previous {
                if let Err(restore) = unsafe { self.0.Add(&previous) } {
                    return Err(format!(
                        "{}; {}",
                        error("Write firewall rule", e),
                        error("Restore previous rule", restore)
                    ));
                }
            }
            return Err(error("Write firewall rule", e));
        }
        Ok(())
    }

    fn remove(&mut self, name: &str, program: &str) -> Result<()> {
        let Some(existing) = self.item(name)? else {
            return Ok(());
        };
        let owner =
            unsafe { existing.ApplicationName() }.map_err(|e| error("Verify rule ownership", e))?;
        if !rules::same_program(&owner.to_string(), program) {
            return Err("Firewall rule ownership changed during removal.".into());
        }
        unsafe { self.0.Remove(&BSTR::from(name)) }.map_err(|e| error("Remove firewall rule", e))
    }
}

fn is_elevated() -> Result<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| error("Read administrator token", e))?;
        let token = OwnedHandle(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0;
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .map_err(|e| error("Check administrator token", e))?;
        Ok(elevation.TokenIsElevated != 0)
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

// Windows argv quoting, not shell/PowerShell syntax. Handles spaces, apostrophes,
// Unicode, quotes and trailing backslashes without interpreting any as code.
fn quote(value: &str) -> String {
    let mut result = String::from("\"");
    let mut slashes = 0;
    for ch in value.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        if ch == '"' {
            result.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
        } else {
            result.extend(std::iter::repeat_n('\\', slashes));
        }
        slashes = 0;
        result.push(ch);
    }
    result.extend(std::iter::repeat_n('\\', slashes * 2));
    result.push('"');
    result
}

fn elevate(action: Action, program: &str) -> Result<i32> {
    let exe = std::env::current_exe().map_err(|e| format!("Locate firewall helper: {e}"))?;
    let exe = wide(exe.as_os_str());
    let args = wide(OsStr::new(&format!(
        "{} {} --elevated",
        action.as_str(),
        quote(program)
    )));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        if e.code().0 as u32 == 0x800704C7 {
            return Ok(3);
        } // UAC cancelled
        return Err(error("Request administrator approval", e));
    }
    if info.hProcess.is_invalid() {
        return Err("No elevated helper process was returned.".into());
    }
    let child = OwnedHandle(info.hProcess);
    if unsafe { WaitForSingleObject(child.0, INFINITE) } != WAIT_OBJECT_0 {
        return Err("Could not wait for elevated firewall setup.".into());
    }
    let mut code = 1;
    unsafe { GetExitCodeProcess(child.0, &mut code) }
        .map_err(|e| error("Read elevated setup result", e))?;
    Ok(code as i32)
}

fn execute(action: Action, program: &str, elevated_child: bool) -> Result<i32> {
    let _com = ComApartment::new()?;
    let mut firewall = Firewall::new()?;
    if rules::plan(&firewall, action, program)?.is_empty() {
        println!("Plenum firewall rules already match; no administrator prompt needed.");
        return Ok(0);
    }
    if action == Action::Check {
        return Ok(2);
    }
    if !is_elevated()? {
        if elevated_child {
            return Err("Firewall setup did not receive administrator permission.".into());
        }
        let code = elevate(action, program)?;
        if code != 0 {
            return Ok(code);
        }
        if !rules::plan(&firewall, action, program)?.is_empty() {
            return Err("Elevated firewall setup could not be verified.".into());
        }
    } else {
        rules::apply(&mut firewall, action, program)?;
    }
    println!(
        "Plenum firewall {} completed (Private / LocalSubnet only).",
        action.as_str()
    );
    Ok(0)
}

fn normalize_program(path: &Path) -> std::io::Result<std::path::PathBuf> {
    Ok(std::path::absolute(path)?.components().collect())
}

pub fn run() -> i32 {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() < 2 || args.len() > 3 || (args.len() == 3 && args[2] != "--elevated") {
        eprintln!("Usage: plenum-firewall <Install|Uninstall|Check> <executable> [--elevated]");
        return 4;
    }
    let Some(action) = args[0].to_str().and_then(|a| Action::parse(a).ok()) else {
        return 4;
    };
    let program = match normalize_program(Path::new(&args[1])) {
        Ok(path) => path,
        Err(e) => {
            eprintln!("Invalid executable path: {e}");
            return 4;
        }
    };
    let Some(program) = program.to_str() else {
        return 4;
    };
    if action == Action::Install && !Path::new(program).is_file() {
        eprintln!("Installed executable not found: {program}");
        return 4;
    }
    match execute(action, program, args.len() == 3) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Plenum firewall {} failed: {e}", action.as_str());
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_argument_quoting_preserves_special_paths() {
        assert_eq!(
            quote(r"C:\Test User's account\Plenum\desktop.exe"),
            r#""C:\Test User's account\Plenum\desktop.exe""#
        );
        assert_eq!(
            quote(r"C:\Plénum\desktop.exe"),
            r#""C:\Plénum\desktop.exe""#
        );
        assert_eq!(quote("path\\"), "\"path\\\\\"");
        assert_eq!(quote("path\"value"), "\"path\\\"value\"");
    }

    #[test]
    fn equivalent_windows_paths_share_the_same_rule_identity() {
        let expected = normalize_program(Path::new(
            r"C:\Users\Test User's account\Plénum\desktop.exe",
        ))
        .unwrap();
        for value in [
            r"C:\Users\\Test User's account\\Plénum\\desktop.exe",
            "C:/Users/Test User's account/Plénum/desktop.exe",
            r"C:\Users\Test User's account\Plénum\nested\..\desktop.exe",
        ] {
            assert_eq!(normalize_program(Path::new(value)).unwrap(), expected);
        }
    }
}
