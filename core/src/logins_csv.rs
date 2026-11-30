//! Login import and export as CSV: UTF-8, header `host,port,username,password`, RFC 4180 quoting.
//!
//! Export quotes every field and ends each record with CRLF. Import accepts quoted or bare fields, a UTF-8 byte
//! order mark and CRLF, LF or CR line ends; every record is checked before anything is saved, so a rejected file
//! leaves the saved logins as they were. Error messages name the record, never its contents.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use crate::vault::{ConflictPolicy, ImportSummary, Login, LoginId, Vault, VaultError};

/// The header, in order.
pub const HEADER: [&str; 4] = ["host", "port", "username", "password"];
/// The file name the export suggests.
pub const SUGGESTED_EXPORT_NAME: &str = "logins_export.csv";

fn invalid(message: impl Into<String>) -> VaultError {
    VaultError::Invalid(message.into())
}

/// The logins as CSV: every field quoted, records ended with CRLF, header first.
pub fn encode(logins: &[Login]) -> String {
    fn record(out: &mut String, fields: [&str; 4]) {
        for (index, field) in fields.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push('"');
            out.push_str(&field.replace('"', "\"\""));
            out.push('"');
        }
        out.push_str("\r\n");
    }
    let mut out = String::new();
    record(&mut out, HEADER);
    for login in logins {
        record(
            &mut out,
            [&login.host, &login.port.to_string(), &login.username, &login.password],
        );
    }
    out
}

/// Reads CSV into logins, checking every record as a saved login is checked.
pub fn decode(data: &[u8]) -> Result<Vec<Login>, VaultError> {
    if std::str::from_utf8(data).is_err() {
        return Err(invalid("CSV must be UTF-8."));
    }
    let bytes = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field: Vec<u8> = Vec::new();
    let (mut quoted, mut closed) = (false, false);
    // Fields split only at ASCII bytes, so each stays valid UTF-8.
    let finish = |row: &mut Vec<String>, field: &mut Vec<u8>, closed: &mut bool| {
        row.push(String::from_utf8_lossy(field).into_owned());
        field.clear();
        *closed = false;
    };
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        index += 1;
        if quoted {
            if byte != b'"' {
                field.push(byte);
            } else if bytes.get(index) == Some(&b'"') {
                field.push(b'"');
                index += 1;
            } else {
                quoted = false;
                closed = true;
            }
        } else if byte == b',' {
            finish(&mut row, &mut field, &mut closed);
        } else if byte == b'\n' || byte == b'\r' {
            if byte == b'\r' && bytes.get(index) == Some(&b'\n') {
                index += 1;
            }
            finish(&mut row, &mut field, &mut closed);
            records.push(std::mem::take(&mut row));
        } else if byte == b'"' && field.is_empty() && !closed {
            quoted = true;
        } else if closed || byte == b'"' {
            return Err(invalid(format!(
                "Invalid quotation in CSV record {}.",
                records.len() + 1
            )));
        } else {
            field.push(byte);
        }
    }
    if quoted {
        return Err(invalid("Unclosed quotation in CSV."));
    }
    if !row.is_empty() || !field.is_empty() || closed {
        finish(&mut row, &mut field, &mut closed);
        records.push(row);
    }
    if records
        .first()
        .is_none_or(|header| header.iter().map(String::as_str).ne(HEADER))
    {
        return Err(invalid("Expected CSV header host,port,username,password."));
    }
    records
        .into_iter()
        .enumerate()
        .skip(1)
        .map(|(offset, record)| {
            let number = offset + 1;
            let [host, port, username, password]: [String; 4] = record
                .try_into()
                .map_err(|_| invalid(format!("Invalid CSV record {number}.")))?;
            let port: i64 = port
                .parse()
                .map_err(|_| invalid(format!("Invalid CSV record {number}.")))?;
            let port = u16::try_from(port)
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| invalid(format!("Record {number}: Port must be between 1 and 65535.")))?;
            let login = Login {
                host,
                port,
                username,
                password,
            };
            login.validate().map_err(|e| invalid(format!("Record {number}: {e}")))?;
            Ok(login)
        })
        .collect()
}

/// Imports CSV bytes into `vault`: all of it or nothing.
pub fn import_bytes(vault: &mut Vault, data: &[u8], policy: ConflictPolicy) -> Result<ImportSummary, VaultError> {
    let logins = decode(data)?;
    vault.import_logins(&logins, policy)
}

/// Imports the CSV file at `path` into `vault`: all of it or nothing.
pub fn import_file(vault: &mut Vault, path: &Path, policy: ConflictPolicy) -> Result<ImportSummary, VaultError> {
    let mut data =
        std::fs::read(path).map_err(|e| VaultError::Io(format!("Couldn't read {}: {e}", file_name(path))))?;
    let result = import_bytes(vault, &data, policy);
    data.fill(0);
    result
}

/// Writes `logins` as CSV to `path`, replacing any file there with a new one only this account can read (0600).
pub fn export_file(path: &Path, logins: &[Login]) -> Result<(), VaultError> {
    let fail = |e: std::io::Error| VaultError::Io(format!("Couldn't write {}: {e}", file_name(path)));
    // The export holds passwords: private from the moment it exists, so an old file is replaced, not reused.
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(fail(e)),
        _ => {}
    }
    let mut file = crate::paths::create_private_file(path).map_err(fail)?;
    let mut text = encode(logins).into_bytes();
    let written = file.write_all(&text).and_then(|()| file.sync_all());
    text.fill(0);
    written.map_err(fail)
}

/// Exports the readable logins whose identities are in `ids` to `path`; returns how many were written.
pub fn export_selected(vault: &Vault, ids: &BTreeSet<LoginId>, path: &Path) -> Result<usize, VaultError> {
    let mut chosen: Vec<Login> = vault
        .logins()?
        .readable
        .into_iter()
        .map(|s| s.login)
        .filter(|l| ids.contains(&l.id()))
        .collect();
    let result = export_file(path, &chosen).map(|()| chosen.len());
    for login in &mut chosen {
        let mut bytes = std::mem::take(&mut login.password).into_bytes();
        bytes.fill(0);
    }
    result
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{ConflictPolicy, ImportSummary, Login, LoginId, Vault};
    use std::collections::BTreeSet;

    fn login(host: &str, port: u16, username: &str, password: &str) -> Login {
        Login::new(host, port, username, password)
    }

    fn message(result: Result<Vec<Login>, VaultError>) -> String {
        result.expect_err("should be refused").to_string()
    }

    #[test]
    fn encodes_like_the_mac_app() {
        let csv = encode(&[login("h.example", 22, "u", "a,b\"c\nd")]);
        assert_eq!(
            csv,
            "\"host\",\"port\",\"username\",\"password\"\r\n\"h.example\",\"22\",\"u\",\"a,b\"\"c\nd\"\r\n"
        );
        assert_eq!(encode(&[]), "\"host\",\"port\",\"username\",\"password\"\r\n");
    }

    #[test]
    fn round_trips_commas_quotes_line_breaks_and_unicode() {
        let logins = vec![
            login("alpha.host", 22, "user1", "pass1,\"quoted\""),
            login("beta.host", 2200, "user2", "line\r\nbreak\rand\nmore"),
            login("192.0.2.100", 2222, "déploy", "ünïcødé 🔑"),
            login("::1", 22, "u", ""),
        ];
        assert_eq!(decode(encode(&logins).as_bytes()).expect("decode"), logins);
    }

    #[test]
    fn reads_unquoted_fields_bom_and_any_line_ending() {
        let expected = vec![login("a.host", 22, "u", "p"), login("b.host", 23, "v", "q")];
        for text in [
            "host,port,username,password\na.host,22,u,p\nb.host,23,v,q",
            "host,port,username,password\r\na.host,22,u,p\r\nb.host,23,v,q\r\n",
            "\u{feff}host,port,username,password\ra.host,22,u,p\rb.host,23,v,q\r",
            "\"host\",port,username,\"password\"\na.host,\"22\",u,p\nb.host,23,v,\"q\"\n",
        ] {
            assert_eq!(decode(text.as_bytes()).expect(text), expected, "{text:?}");
        }
        assert_eq!(decode(b"host,port,username,password\n").expect("header only"), vec![]);
        assert_eq!(
            decode(b"host,port,username,password\nh,22,u,\n").expect("empty password"),
            vec![login("h", 22, "u", "")]
        );
    }

    #[test]
    fn refuses_malformed_files_without_echoing_passwords() {
        assert_eq!(message(decode(b"")), "Expected CSV header host,port,username,password.");
        assert_eq!(
            message(decode(b"Host,Port,Username,Password\n")),
            "Expected CSV header host,port,username,password."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,22,u,\"open-secret")),
            "Unclosed quotation in CSV."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,22,u,pa\"ss-secret\n")),
            "Invalid quotation in CSV record 2."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,22,u,\"x\"y-secret\n")),
            "Invalid quotation in CSV record 2."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,22,u\n")),
            "Invalid CSV record 2."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,22,u,p,extra-secret\n")),
            "Invalid CSV record 2."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,NOT_A_PORT,u,p\n")),
            "Invalid CSV record 2."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,22,u,p\n\n")),
            "Invalid CSV record 3."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,70000,u,p\n")),
            "Record 2: Port must be between 1 and 65535."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,0,u,p\n")),
            "Record 2: Port must be between 1 and 65535."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nbad host,22,u,p\n")),
            "Record 2: Enter a valid hostname, SSH alias, or IP address."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,22,a@b,p\n")),
            "Record 2: Enter a valid SSH username."
        );
        assert_eq!(
            message(decode(b"host,port,username,password\nh,22,u,\xff\xfe\n")),
            "CSV must be UTF-8."
        );
    }

    #[test]
    fn a_rejected_import_leaves_the_saved_logins_as_they_were() {
        let dir = tempfile::tempdir().expect("dir");
        let mut vault = Vault::try_open(&dir.path().join("logins.sqlite3"), 1_000).expect("vault");
        vault.choose_plain_text().expect("plain");
        vault
            .save_login(&login("critical.prod", 22, "sysadmin", "do_not_lose_me"))
            .expect("save");
        let bad = dir.path().join("bad.csv");
        std::fs::write(
            &bad,
            "host,port,username,password\nvalid.host,22,alice,secret1\ninvalid.host,NOT_A_PORT,bob,secret2\n",
        )
        .expect("write");
        assert!(import_file(&mut vault, &bad, ConflictPolicy::Overwrite).is_err());
        let list = vault.logins().expect("logins").readable;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].login.host, "critical.prod");

        let good = dir.path().join("good.csv");
        std::fs::write(
            &good,
            encode(&[
                login("CRITICAL.PROD", 22, "sysadmin", "new"),
                login("b.host", 22, "x", "y"),
            ]),
        )
        .expect("write");
        let summary = import_file(&mut vault, &good, ConflictPolicy::Overwrite).expect("import");
        assert_eq!(
            summary,
            ImportSummary {
                added: 1,
                updated: 1,
                skipped: 0
            }
        );
        assert!(import_file(&mut vault, &dir.path().join("missing.csv"), ConflictPolicy::Overwrite).is_err());
    }

    #[test]
    fn export_writes_only_the_chosen_logins_to_a_private_file() {
        let dir = tempfile::tempdir().expect("dir");
        let mut vault = Vault::try_open(&dir.path().join("logins.sqlite3"), 1_000).expect("vault");
        vault.choose_plain_text().expect("plain");
        for l in [
            login("a.host", 22, "u", "pa"),
            login("b.host", 22, "u", "pb"),
            login("c.host", 22, "u", "pc"),
        ] {
            vault.save_login(&l).expect("save");
        }
        let path = dir.path().join(SUGGESTED_EXPORT_NAME);
        std::fs::write(
            &path,
            "old contents that are much longer than the export will be, to check truncation ......",
        )
        .expect("old");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        }
        let chosen: BTreeSet<LoginId> = [LoginId::new("A.HOST", 22, "u"), LoginId::new("c.host", 22, "u")]
            .into_iter()
            .collect();
        assert_eq!(export_selected(&vault, &chosen, &path).expect("export"), 2);
        let back = decode(&std::fs::read(&path).expect("read")).expect("decode");
        assert_eq!(
            back,
            vec![login("a.host", 22, "u", "pa"), login("c.host", 22, "u", "pc")]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777,
                0o600
            );
        }

        let fresh = dir.path().join("fresh.csv");
        export_file(&fresh, &[login("z.host", 22, "u", "pz")]).expect("export");
        assert_eq!(decode(&std::fs::read(&fresh).expect("read")).expect("decode").len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&fresh).expect("meta").permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(export_file(&dir.path().join("no-such-dir").join("x.csv"), &[]).is_err());
    }
}
