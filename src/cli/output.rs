//! What a command prints. Every line goes through [`say!`], [`show!`] or
//! [`show_text!`], which leave the secret of a voucher out, wherever it came
//! from: a path, a variable, a file or the service. A test finds a command
//! that prints in another way.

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
    use std::path::Path;

    #[test]
    fn no_command_prints_past_the_redaction() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![source.join("main.rs"), source.join("cli.rs")];
        files.extend(std::fs::read_dir(source.join("cli")).unwrap().map(|entry| entry.unwrap().path()));
        assert!(files.len() > 10 && files.contains(&source.join("cli/output.rs")));
        for file in files.iter().filter(|file| !file.ends_with("cli/output.rs")) {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(!text.contains("print!(") && !text.contains("println!("), "{} prints by itself: use say! or show!", file.display());
        }
    }
}
