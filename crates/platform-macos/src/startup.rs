//! Starting with the computer, as a login item. The person sees it, and can
//! turn it off, in System Settings > General > Login Items.

use objc2_service_management::{SMAppService, SMAppServiceStatus};

/// Works only from an app bundle: the Mac refuses a bare program.
pub fn set_start_with_computer(on: bool) -> Result<(), String> {
    // SAFETY: plain calls without conditions.
    let result = unsafe {
        let app = SMAppService::mainAppService();
        let status = app.status();
        if on && status != SMAppServiceStatus::Enabled {
            app.registerAndReturnError()
        } else if !on && status != SMAppServiceStatus::NotRegistered {
            app.unregisterAndReturnError()
        } else {
            Ok(())
        }
    };
    result.map_err(|e| e.localizedDescription().to_string())
}

/// Whether it will start. Not while the person has turned it off themselves.
pub fn starts_with_computer() -> bool {
    // SAFETY: as above.
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}
