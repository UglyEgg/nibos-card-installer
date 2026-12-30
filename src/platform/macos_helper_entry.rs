//! Managed service with authenticated operation dispatch. Bundle assembly does
//! not activate it, and the native GUI card backend remains disabled.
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
        Some("--native-operation-version") => {
            println!(
                "{}",
                serde_json::json!({"kind":"nibos-native-helper","version":env!("CARGO_PKG_VERSION"),
                    "native_bootstrap_protocol":1,"native_install_protocol":2,
                    "physical_operations_available":true})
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
