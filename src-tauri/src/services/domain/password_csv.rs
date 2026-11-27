//! Passwords from a browser's or a password manager's CSV export, pure.
//!
//! Columns are found by their header, ignoring case:
//!
//! | What     | Header names                          |
//! | -------- | ------------------------------------- |
//! | Site     | `url`, `login_uri`, `website`         |
//! | Username | `username`, `login_username`, `email` |
//! | Password | `password`, `login_password`          |
//! | Name     | `name`, `title` (optional)            |
//!
//! That reads Chrome, Edge, Firefox, Bitwarden (`login_*`) and 1Password
//! (`Title,Url,...`, or `website` in older exports).
//!
//! A row becomes a password only with an `https` site (its exact host, as
//! a key's bound site is kept) and a password. Every other row is listed
//! as skipped, by its line, never with its contents. A value never goes
//! into an error message.

use serde::Serialize;
use specta::Type;
use zeroize::Zeroizing;

use super::lock_box::normalize_bound_host;

const SITE_COLUMNS: &[&str] = &["url", "login_uri", "website"];
const USERNAME_COLUMNS: &[&str] = &["username", "login_username", "email"];
const PASSWORD_COLUMNS: &[&str] = &["password", "login_password"];
const TITLE_COLUMNS: &[&str] = &["name", "title"];
/// The longest title kept
const MAX_TITLE_CHARS: usize = 200;

/// One password read from the file
pub struct CsvLogin {
    /// The file's line it came from
    pub line: u64,
    /// The exact host, as a bound site is kept
    pub site: String,
    pub username: Zeroizing<String>,
    pub password: Zeroizing<String>,
    pub title: Option<String>,
}

/// Why a row wasn't read as a password
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SkipReason {
    /// No site in the row
    NoSite,
    /// Not an `https` address on its default port (`http://`, an app's
    /// `android://` link)
    NotHttps,
    /// An address, but not a site name (an IP address, a broken name)
    NotASite,
    /// No password in the row
    NoPassword,
    /// The same site and username came earlier in the file
    Repeated,
    /// The row couldn't be read
    Unreadable,
}

/// A row skipped, by its line
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    #[specta(type = f64)]
    pub line: u64,
    pub reason: SkipReason,
}

/// What a file holds
pub struct ParsedCsv {
    pub logins: Vec<CsvLogin>,
    pub skipped: Vec<Skipped>,
}

/// Where each column is
struct Columns {
    site: usize,
    username: Option<usize>,
    password: usize,
    title: Option<usize>,
}

fn find(headers: &csv::StringRecord, names: &[&str]) -> Option<usize> {
    headers.iter().position(|header| {
        let header = header
            .trim()
            .trim_start_matches('\u{feff}')
            .to_ascii_lowercase();
        names.contains(&header.as_str())
    })
}

impl Columns {
    fn of(headers: &csv::StringRecord) -> Result<Self, String> {
        let (Some(site), Some(password)) =
            (find(headers, SITE_COLUMNS), find(headers, PASSWORD_COLUMNS))
        else {
            return Err(
                "That file has no url and password columns: export your passwords as a CSV from your browser or password manager"
                    .to_string(),
            );
        };
        Ok(Self {
            site,
            username: find(headers, USERNAME_COLUMNS),
            password,
            title: find(headers, TITLE_COLUMNS),
        })
    }
}

/// The site a password is for: the exact host of an `https` address on
/// its default port
pub fn site_of(address: &str) -> Result<String, SkipReason> {
    // Bitwarden puts every address of a login in one cell
    let address = address.split(',').next().unwrap_or_default().trim();
    if address.is_empty() {
        return Err(SkipReason::NoSite);
    }
    let url = reqwest::Url::parse(address).map_err(|_| SkipReason::NotASite)?;
    if url.scheme() != "https" || url.port().is_some() {
        return Err(SkipReason::NotHttps);
    }
    let host = url.domain().ok_or(SkipReason::NotASite)?;
    normalize_bound_host(host).map_err(|_| SkipReason::NotASite)
}

fn cell(record: &csv::StringRecord, column: Option<usize>) -> &str {
    column.and_then(|c| record.get(c)).unwrap_or_default()
}

/// The passwords in `text`, a CSV export with a header row
pub fn parse(text: &str) -> Result<ParsedCsv, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers = reader
        .headers()
        .map_err(|_| "That file isn't a CSV with a header row".to_string())?
        .clone();
    let columns = Columns::of(&headers)?;
    let mut logins: Vec<CsvLogin> = Vec::new();
    let mut skipped = Vec::new();
    let mut record = csv::StringRecord::new();
    loop {
        let line = reader.position().line();
        match reader.read_record(&mut record) {
            Ok(false) => break,
            Ok(true) => {}
            Err(_) => {
                skipped.push(Skipped {
                    line,
                    reason: SkipReason::Unreadable,
                });
                continue;
            }
        }
        let line = record.position().map_or(line, csv::Position::line);
        match read_row(&record, &columns, line) {
            Ok(login) => {
                let repeated = logins
                    .iter()
                    .any(|l| l.site == login.site && *l.username == *login.username);
                if repeated {
                    skipped.push(Skipped {
                        line,
                        reason: SkipReason::Repeated,
                    });
                } else {
                    logins.push(login);
                }
            }
            Err(reason) => skipped.push(Skipped { line, reason }),
        }
    }
    Ok(ParsedCsv { logins, skipped })
}

fn read_row(
    record: &csv::StringRecord,
    columns: &Columns,
    line: u64,
) -> Result<CsvLogin, SkipReason> {
    // A blank line in the export
    if record.iter().all(|c| c.trim().is_empty()) {
        return Err(SkipReason::NoSite);
    }
    let site = site_of(cell(record, Some(columns.site)))?;
    let password = cell(record, Some(columns.password));
    if password.is_empty() {
        return Err(SkipReason::NoPassword);
    }
    let title = cell(record, columns.title).trim();
    Ok(CsvLogin {
        line,
        site,
        username: Zeroizing::new(cell(record, columns.username).trim().to_string()),
        password: Zeroizing::new(password.to_string()),
        title: (!title.is_empty()).then(|| title.chars().take(MAX_TITLE_CHARS).collect()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> ParsedCsv {
        parse(text).unwrap()
    }

    fn summary(parsed: &ParsedCsv) -> Vec<(String, String, String)> {
        parsed
            .logins
            .iter()
            .map(|l| {
                (
                    l.site.clone(),
                    l.username.to_string(),
                    l.password.to_string(),
                )
            })
            .collect()
    }

    fn one(site: &str, user: &str, password: &str) -> (String, String, String) {
        (site.into(), user.into(), password.into())
    }

    #[test]
    fn chrome_and_edge_exports_read() {
        let parsed = read(
            "name,url,username,password,note\n\
             GitHub,https://github.com/login,ada,pw-1,\n\
             Bank,https://online.bank.example/,ada@example.com,\"p,w\"\"2\",my note\n",
        );
        assert_eq!(
            summary(&parsed),
            [
                one("github.com", "ada", "pw-1"),
                one("online.bank.example", "ada@example.com", "p,w\"2")
            ]
        );
        assert_eq!(parsed.logins[0].title.as_deref(), Some("GitHub"));
        assert_eq!(parsed.logins[1].line, 3);
        assert!(parsed.skipped.is_empty());
    }

    #[test]
    fn firefox_exports_read() {
        let parsed = read(
            "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\",\"timeCreated\",\"timeLastUsed\",\"timePasswordChanged\"\n\
             \"https://accounts.example.com\",\"ada\",\"fx-pw\",,\"https://accounts.example.com\",\"{1}\",\"1\",\"1\",\"1\"\n",
        );
        assert_eq!(
            summary(&parsed),
            [one("accounts.example.com", "ada", "fx-pw")]
        );
        assert_eq!(parsed.logins[0].title, None);
    }

    #[test]
    fn bitwarden_exports_read() {
        let parsed = read(
            "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n\
             ,,login,Mail,,,0,\"https://mail.example.com,https://other.example.com\",ada,bw-pw,\n\
             ,,note,A secure note,text,,0,,,,\n",
        );
        assert_eq!(summary(&parsed), [one("mail.example.com", "ada", "bw-pw")]);
        assert_eq!(parsed.logins[0].title.as_deref(), Some("Mail"));
        assert_eq!(
            parsed.skipped,
            [Skipped {
                line: 3,
                reason: SkipReason::NoSite
            }]
        );
    }

    #[test]
    fn one_password_exports_read() {
        // 1Password 8
        let parsed = read(
            "Title,Url,Username,Password,OTPAuth,Favorite,Archived,Tags,Notes\n\
             Shop,https://shop.example.com/account,ada,op-pw,,false,false,,\n",
        );
        assert_eq!(summary(&parsed), [one("shop.example.com", "ada", "op-pw")]);
        assert_eq!(parsed.logins[0].title.as_deref(), Some("Shop"));
        // Older exports name the site's column `website`
        let parsed = read(
            "title,website,username,password,notes\nShop,https://shop.example.com,ada,op-pw,\n",
        );
        assert_eq!(summary(&parsed), [one("shop.example.com", "ada", "op-pw")]);
    }

    #[test]
    fn rows_without_an_https_site_or_a_password_are_skipped_by_line() {
        let parsed = read(
            "\u{feff}URL,Email,Password\n\
             http://plain.example.com,ada,pw\n\
             android://abc@com.example.app/,ada,pw\n\
             https://10.0.0.1/,ada,pw\n\
             https://ok.example.com:8443/,ada,pw\n\
             ,ada,pw\n\
             https://nopw.example.com,ada,\n\
             https://ok.example.com,ada,pw-1\n\
             https://ok.example.com,ada,pw-2\n\
             https://ok.example.com,bob,pw-3\n",
        );
        assert_eq!(
            summary(&parsed),
            [
                one("ok.example.com", "ada", "pw-1"),
                one("ok.example.com", "bob", "pw-3")
            ]
        );
        let reasons: Vec<(u64, SkipReason)> =
            parsed.skipped.iter().map(|s| (s.line, s.reason)).collect();
        assert_eq!(
            reasons,
            [
                (2, SkipReason::NotHttps),
                (3, SkipReason::NotHttps),
                (4, SkipReason::NotASite),
                (5, SkipReason::NotHttps),
                (6, SkipReason::NoSite),
                (7, SkipReason::NoPassword),
                (9, SkipReason::Repeated),
            ]
        );
    }

    #[test]
    fn a_file_without_the_columns_is_refused_without_its_contents() {
        for text in [
            "",
            "a,b\nsecret-1,secret-2\n",
            "url,username\nhttps://x.example.com,secret-1\n",
        ] {
            let error = parse(text).err().unwrap_or_default();
            assert!(error.contains("url and password"), "{error}");
            assert!(!error.contains("secret"), "{error}");
        }
    }

    #[test]
    fn a_site_is_its_exact_host() {
        assert_eq!(
            site_of("https://API.Example.com/x?y").unwrap(),
            "api.example.com"
        );
        assert_eq!(site_of("https://bücher.de/").unwrap(), "xn--bcher-kva.de");
        assert_eq!(site_of("https://example.com:443/").unwrap(), "example.com");
        assert_eq!(site_of("example.com"), Err(SkipReason::NotASite));
        assert_eq!(site_of("  "), Err(SkipReason::NoSite));
    }
}
