//! What the service logs, which is what it writes to standard error. Every line goes through [`log!`], which leaves the secret of a voucher out, wherever it came from. The test in `src/cli/output.rs` finds whatever prints otherwise.

/// Writes a line to the log.
macro_rules! log {
    ($($message:tt)*) => { eprintln!("{}", $crate::server::terms::without_vouchers(&format!($($message)*))) };
}

pub(super) use log;
