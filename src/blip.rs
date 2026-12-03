//! Envoi de fichiers à Blip.
//!
//! Blip installe une commande de menu contextuel de l'Explorateur (« Envoyer avec
//! Blip ») sous forme de serveur COM. On l'appelle directement, comme le ferait
//! l'Explorateur. Si ça échoue, on lance blip.exe avec les chemins en argument.

use windows::{
    core::{GUID, HSTRING},
    Win32::{
        Foundation::*,
        System::Com::*,
        UI::{
            Shell::{Common::ITEMIDLIST, *},
            WindowsAndMessaging::PostMessageW,
        },
    },
};

const BLIP_VERB: GUID = GUID::from_u128(0x160a73d9_5263_41b8_b9c7_930db8da5d5c);

pub fn send(paths: Vec<String>, hwnd: isize, done_msg: u32) {
    std::thread::spawn(move || {
        let ok = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let ok = via_shell_verb(&paths).is_ok() || via_exe(&paths);
            CoUninitialize();
            ok
        };
        unsafe {
            let _ = PostMessageW(HWND(hwnd as _), done_msg, WPARAM(ok as usize), LPARAM(0));
        }
    });
}

unsafe fn via_shell_verb(paths: &[String]) -> windows::core::Result<()> {
    let cmd: IExplorerCommand =
        CoCreateInstance(&BLIP_VERB, None, CLSCTX_LOCAL_SERVER | CLSCTX_INPROC_SERVER)?;
    let pidls: Vec<*mut ITEMIDLIST> = paths
        .iter()
        .map(|p| ILCreateFromPathW(&HSTRING::from(p.as_str())))
        .filter(|p| !p.is_null())
        .collect();
    if pidls.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    let refs: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
    let result = SHCreateShellItemArrayFromIDLists(&refs).and_then(|items| cmd.Invoke(&items, None));
    for p in pidls {
        ILFree(Some(p));
    }
    result
}

fn via_exe(paths: &[String]) -> bool {
    std::process::Command::new("blip.exe").args(paths).spawn().is_ok()
}

/// Ouvre Blip sans fichier (clic sur la zone de dépôt).
pub fn open() {
    let _ = std::process::Command::new("blip.exe").spawn();
}
