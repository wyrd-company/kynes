//! What a command prints. Every line goes through [`say!`], [`show!`] or
//! [`show_text!`], which leave the secret of a voucher out, wherever it came
//! from: a path, a variable, a file or the service. What the service logs goes
//! through `log!` in the same way. A test finds whatever prints otherwise.

/// Prints a line to standard error.
macro_rules! say {
    ($($message:tt)*) => { eprintln!("{}", $crate::server::terms::without_vouchers(&format!($($message)*))) };
}

/// Prints a line to standard output.
macro_rules! show {
    ($($message:tt)*) => { println!("{}", $crate::server::terms::without_vouchers(&format!($($message)*))) };
}

/// Prints to standard output, without a line break of its own.
macro_rules! show_text {
    ($($message:tt)*) => { print!("{}", $crate::server::terms::without_vouchers(&format!($($message)*))) };
}

pub(super) use {say, show, show_text};

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// The two places that print, for the commands and for the service.
    const PRINTS: [&str; 2] = ["cli/output.rs", "server/log.rs"];

    /// Every file under `dir`, at any depth.
    fn files(dir: &Path) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
        entries.flat_map(|path| if path.is_dir() { files(&path) } else { vec![path] }).collect()
    }

    #[test]
    fn nothing_prints_past_the_redaction() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let files = files(&source);
        assert!(files.len() > 40 && PRINTS.iter().all(|prints| files.contains(&source.join(prints))));
        for file in files.iter().filter(|file| !PRINTS.iter().any(|prints| file.ends_with(prints))) {
            let text = std::fs::read_to_string(file).unwrap();
            for prints in ["print!(", "println!(", "dbg!(", "stderr()", "stdout()"] {
                assert!(!text.contains(prints), "{} has {prints}: use say! or show! in a command, and log! in the service", file.display());
            }
        }
    }
}
