//! Managed bootstrap and separate staged operation service. The shipped plist
//! uses only the read-only bootstrap; the GUI card backend remains disabled.
use std::io;
unsafe extern "C" {
    fn nibos_macos_service_main() -> i32;
}
pub fn run() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unexpected native helper arguments",
        ));
    }
    match args[0].to_str() {
        Some("--native-bootstrap-version") => {
            println!(
                "{{\"kind\":\"nibos-native-helper\",\"native_bootstrap_protocol\":1,\"physical_operations_available\":false}}"
            );
            Ok(())
        }
        Some("--native-operation-service") => super::macos_install::service(),
        Some("--native-service") => {
            // SAFETY: fixed root-only, bounded, read-only listener; no caller pointer is supplied.
            let code = unsafe { nibos_macos_service_main() };
            if code == 0 {
                Ok(())
            } else {
                Err(io::Error::from_raw_os_error(code))
            }
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported native helper operation; card operations remain disabled",
        )),
    }
}
