use anyhow::{Context, Result, ensure};
use std::os::windows::ffi::OsStrExt;
use windows::{
    Win32::{
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, REG_SZ, RegCloseKey, RegCreateKeyW, RegSetValueExW,
        },
        UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
    },
    core::{HSTRING, PCWSTR, w},
};

pub fn handle_startup() -> bool {
    let Some(address) = std::env::args_os().nth(1) else {
        return false;
    };
    let address = address.to_string_lossy();
    if !address.starts_with("moloshare:") {
        return false;
    }
    if let Err(error) = open_remote_link(&address) {
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(error.to_string()),
                w!("Molo Share"),
                MB_OK | MB_ICONERROR,
            )
        };
    }
    true
}

fn open_remote_link(address: &str) -> Result<()> {
    crate::desktop_remote::viewer::run_link(&remote_link_code(address)?)
}

fn remote_link_code(address: &str) -> Result<String> {
    ensure!(
        address.len() <= 2048,
        "This Remote Control link is too long."
    );
    let link = url::Url::parse(address).context("This Remote Control link is invalid.")?;
    ensure!(
        link.scheme() == "moloshare"
            && link.host_str() == Some("remote")
            && matches!(link.path(), "" | "/")
            && link.username().is_empty()
            && link.password().is_none()
            && link.port().is_none()
            && link.fragment().is_none(),
        "This Remote Control link is invalid."
    );
    let mut query = link.query_pairs();
    let (key, code) = query
        .next()
        .context("This Remote Control link is missing its code.")?;
    ensure!(
        key == "code" && query.next().is_none(),
        "This Remote Control link is invalid."
    );
    Ok(code.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_link_decodes_one_code_and_rejects_other_routes() {
        assert_eq!(
            remote_link_code("moloshare://remote?code=MOLODESK%3A%7B%7D").unwrap(),
            "MOLODESK:{}"
        );
        assert!(remote_link_code("moloshare://remote?code=a&code=b").is_err());
        assert!(remote_link_code("moloshare://remote/another?code=a").is_err());
    }
}

pub fn register() -> Result<()> {
    let executable = std::env::current_exe()?;
    set_strings(
        w!(r"Software\Classes\moloshare"),
        &[
            (PCWSTR::null(), "URL:Molo Share".as_ref()),
            (w!("URL Protocol"), "".as_ref()),
        ],
    )?;
    let mut command = std::ffi::OsString::from("\"");
    command.push(executable);
    command.push("\" \"%1\"");
    set_strings(
        w!(r"Software\Classes\moloshare\shell\open\command"),
        &[(PCWSTR::null(), &command)],
    )
}

fn set_strings(path: PCWSTR, values: &[(PCWSTR, &std::ffi::OsStr)]) -> Result<()> {
    let mut key = HKEY::default();
    unsafe { RegCreateKeyW(HKEY_CURRENT_USER, path, &mut key).ok()? };
    let result = values.iter().try_for_each(|(name, value)| {
        let data: Vec<u8> = value
            .encode_wide()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        unsafe { RegSetValueExW(key, *name, None, REG_SZ, Some(&data)).ok() }
    });
    let _ = unsafe { RegCloseKey(key) };
    Ok(result?)
}
