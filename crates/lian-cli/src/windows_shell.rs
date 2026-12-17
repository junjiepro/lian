//! Presentation for legacy Windows shell interfaces, never installation identity.
use anyhow::Result;

pub(super) fn path(value: &str) -> Result<String> {
    let path = if let Some(unc) = value.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(drive) = value.strip_prefix(r"\\?\") {
        drive.to_string()
    } else {
        value.to_string()
    };
    anyhow::ensure!(
        !path.chars().any(char::is_control) && path.encode_utf16().count() < 260,
        "Legacy Windows shell path is invalid or too long"
    );
    let components = if let Some(unc) = path.strip_prefix(r"\\") {
        anyhow::ensure!(
            !unc.starts_with(['?', '.']),
            "Unsupported Windows device namespace"
        );
        let components: Vec<_> = unc.split('\\').collect();
        anyhow::ensure!(
            components.len() >= 2 && !components[0].is_empty() && !components[1].is_empty(),
            "Incomplete Windows UNC path"
        );
        components
    } else {
        let bytes = path.as_bytes();
        anyhow::ensure!(
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\',
            "Unsupported Windows shell path namespace"
        );
        path[3..].split('\\').collect()
    };
    for (index, part) in components.iter().enumerate() {
        if part.is_empty() && index + 1 == components.len() {
            continue;
        }
        anyhow::ensure!(
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.contains(['/', ':', '"', '<', '>', '|', '*', '?', ';']),
            "Ambiguous legacy Windows shell path component"
        );
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        anyhow::ensure!(
            !matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
            ) && !(stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|tail| matches!(
                    tail,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                ))),
            "Reserved legacy Windows shell path component"
        );
    }
    Ok(path)
}

pub(super) fn failure(stage: &str, code: Option<i32>, stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(&stderr[..stderr.len().min(8192)]);
    let details: Vec<_> = text
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line
                .strip_prefix("LIAN_LIFECYCLE ")?
                .split_ascii_whitespace()
                .collect();
            if fields.len() != 3 {
                return None;
            }
            let stage = fields[0].strip_prefix("stage=")?;
            let kind = fields[1].strip_prefix("type=")?;
            let hresult = fields[2].strip_prefix("hresult=")?;
            let identifier = |value: &str, limit| {
                !value.is_empty()
                    && value.len() <= limit
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._+".contains(&byte))
            };
            (identifier(stage, 64)
                && identifier(kind, 128)
                && hresult.len() == 8
                && hresult.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| format!("stage={stage} type={kind} hresult={hresult}"))
        })
        .take(3)
        .collect();
    format!(
        "Windows lifecycle [{stage}] failed (exit={code:?}; {})",
        if details.is_empty() {
            "no typed diagnostic".into()
        } else {
            details.join("; ")
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_paths_preserve_names_and_diagnostics_exclude_messages() {
        for (input, expected) in [
            (
                r"\\?\C:\Users\a b\[ab]\it's.txt",
                r"C:\Users\a b\[ab]\it's.txt",
            ),
            (r"\\?\UNC\server\share\bin", r"\\server\share\bin"),
            (r"C:\Lian\bin", r"C:\Lian\bin"),
        ] {
            assert_eq!(path(input).unwrap(), expected);
        }
        for input in [
            r"\\?\GLOBALROOT\Device\x",
            r"\\.\NUL",
            r"C:\x.\bin",
            r"C:\x \bin",
            r"C:\CON.txt",
            r"C:\COM¹\bin",
            r"C:\a;b\bin",
            r"C:\x\..\bin",
        ] {
            assert!(path(input).is_err(), "{input}");
        }
        let stderr = b"private exception message\nLIAN_LIFECYCLE stage=acl.apply type=System.IO.IOException hresult=80070006\nLIAN_LIFECYCLE stage=bad%0A type=x hresult=00000000\n";
        let result = failure("acl.restrict", Some(1), stderr);
        assert!(result.contains("stage=acl.apply type=System.IO.IOException hresult=80070006"));
        assert!(!result.contains("private") && !result.contains("bad%0A"));
    }
}
