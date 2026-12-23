//! What runs in a tab that is only there to use up the key of an open (RFD 0001,
//! "An open without an answer").
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};

/// The file that belongs to the open.
pub const FILE_VARIABLE: &str = "ONO_PLACEHOLDER_FILE";
/// A tab that is gone at once would break the event stream.
const STAYS: Duration = Duration::from_secs(5);

/// Says that this block is a placeholder. Another one may do so at the same time.
/// onod has made the file, and removes it once the open is settled.
pub fn sign(file: &Path, block: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().append(true).open(file)?;
    file.write_all(format!("{block}\n").as_bytes())
}

pub fn has_signed(file: &Path, block: &str) -> bool {
    let signed = std::fs::read_to_string(file).unwrap_or_default();
    // Without its line break an id may be cut off.
    let mut lines = signed.split_inclusive('\n');
    lines.any(|line| line.strip_suffix('\n') == Some(block))
}

pub fn run() -> ExitCode {
    let signed = match (std::env::var_os(FILE_VARIABLE), std::env::var("REX_BLOCK")) {
        (Some(file), Ok(block)) => sign(Path::new(&file), &block),
        _ => Err(io::Error::other("only onod starts this, in a tab of Rex")),
    };
    if let Err(error) = &signed {
        eprintln!("{error}");
    }
    std::thread::sleep(STAYS);
    // Rex keeps the tab of a program that fails at once.
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not a test but the program that `engine`'s tests run in a tab.
    #[test]
    fn as_a_placeholder() {
        if std::env::var_os(FILE_VARIABLE).is_some() {
            assert_eq!(run(), ExitCode::SUCCESS);
        }
    }

    #[test]
    fn only_a_whole_line_is_a_signature() {
        let name = format!("onod-placeholder-{}", std::process::id());
        let file = std::env::temp_dir().join(name);
        assert!(sign(&file, "block:1").is_err(), "onod makes the file");
        assert!(!has_signed(&file, "block:1"));
        std::fs::write(&file, "").unwrap();
        sign(&file, "block:1").unwrap();
        sign(&file, "block:22").unwrap();
        for (block, signed) in [("block:1", true), ("block:22", true), ("block:2", false)] {
            assert_eq!(has_signed(&file, block), signed, "{block}");
        }
        std::fs::write(&file, "block:3").unwrap();
        assert!(!has_signed(&file, "block:3"));
        std::fs::remove_file(file).unwrap();
    }
}
