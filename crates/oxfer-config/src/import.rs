//! Import of saved servers from FileZilla (`sitemanager.xml`) and WinSCP
//! (`WinSCP.ini`, or the registry on Windows).
//!
//! Folders become groups. Saved passwords are read where the other program
//! stores them reversibly (not behind its master password) and go to the
//! [`SecretStore`], never into the config file.

use crate::{AuthMethod, Config, Error, Profile, Protocol, Result, Secret, SecretStore};
use base64::Engine;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Stands for WinSCP's registry storage where a file path is expected.
pub const WINSCP_REGISTRY: &str = r"HKCU\Software\Martin Prikryl\WinSCP 2\Sessions";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForeignApp {
    FileZilla,
    WinScp,
}

impl ForeignApp {
    pub fn name(self) -> &'static str {
        match self {
            ForeignApp::FileZilla => "FileZilla",
            ForeignApp::WinScp => "WinSCP",
        }
    }
}

/// A list of saved servers found on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub app: ForeignApp,
    /// A file, or [`WINSCP_REGISTRY`].
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct Server {
    pub profile: Profile,
    pub password: Option<Secret>,
    /// A password is saved but cannot be read (master password).
    pub locked_password: bool,
}

/// What was read from the other program.
#[derive(Debug, Clone)]
pub struct Foreign {
    pub app: ForeignApp,
    /// Profile names are unique within this list.
    pub servers: Vec<Server>,
    /// Names of entries that oxfer cannot connect to (WebDAV, S3, ...).
    pub unsupported: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignReport {
    pub app: ForeignApp,
    pub added: Vec<String>,
    pub replaced: Vec<String>,
    pub skipped: Vec<String>,
    pub unsupported: Vec<String>,
    /// Number of passwords stored.
    pub passwords: usize,
    /// Imported profiles whose password is behind a master password.
    pub locked: Vec<String>,
}

fn filezilla_path(config_home: &Path) -> PathBuf {
    let dir = if cfg!(windows) {
        "FileZilla"
    } else {
        "filezilla"
    };
    config_home.join(dir).join("sitemanager.xml")
}

/// The server lists of FileZilla and WinSCP in their usual places.
pub fn detect_sources() -> Vec<Source> {
    let mut found = Vec::new();
    if let Some(dirs) = directories::BaseDirs::new() {
        // FileZilla uses `~/.config` on macOS too.
        let home = if cfg!(windows) {
            dirs.config_dir().to_path_buf()
        } else {
            dirs.home_dir().join(".config")
        };
        let mut add = |app, p: PathBuf| {
            if p.is_file() {
                found.push(Source {
                    app,
                    path: p.to_string_lossy().into_owned(),
                });
            }
        };
        add(ForeignApp::FileZilla, filezilla_path(&home));
        if cfg!(windows) {
            add(ForeignApp::WinScp, dirs.config_dir().join("WinSCP.ini"));
        }
    }
    #[cfg(windows)]
    if registry_sections().is_ok_and(|s| !s.is_empty()) {
        found.push(Source {
            app: ForeignApp::WinScp,
            path: WINSCP_REGISTRY.into(),
        });
    }
    found
}

/// Reads `path` (or [`WINSCP_REGISTRY`]). `None` means that it is neither a
/// FileZilla nor a WinSCP list, e.g. an oxfer export.
pub fn read(path: &Path) -> Result<Option<Foreign>> {
    #[cfg(windows)]
    if path.as_os_str() == WINSCP_REGISTRY {
        return Ok(Some(from_winscp(registry_sections()?)));
    }
    let io = |source| Error::Io {
        path: path.into(),
        source,
    };
    let bytes = std::fs::read(path).map_err(io)?;
    parse(&String::from_utf8_lossy(&bytes)).map_err(|message| Error::Parse {
        path: path.into(),
        message,
    })
}

/// [`read`] for the content of a file.
pub fn parse(text: &str) -> std::result::Result<Option<Foreign>, String> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with('<') {
        return parse_filezilla(text).map(Some);
    }
    let is_winscp = text.lines().any(|l| {
        let l = l.trim();
        l.starts_with("[Sessions\\") || l.starts_with("[Configuration")
    });
    Ok(is_winscp.then(|| from_winscp(ini_sections(text))))
}

impl Config {
    /// Adds the servers of another program. A profile of the same name for the
    /// same server is skipped (or replaced, with `overwrite`); for a different
    /// server the new one is added as `name (FileZilla)`, unless `overwrite`.
    pub fn import_foreign(
        &mut self,
        foreign: Foreign,
        secrets: &dyn SecretStore,
        with_passwords: bool,
        overwrite: bool,
    ) -> Result<ForeignReport> {
        let app = foreign.app;
        let mut report = ForeignReport {
            app,
            added: Vec::new(),
            replaced: Vec::new(),
            skipped: Vec::new(),
            unsupported: foreign.unsupported,
            passwords: 0,
            locked: Vec::new(),
        };
        for server in foreign.servers {
            let Server {
                mut profile,
                password,
                locked_password,
            } = server;
            let password = password.filter(|_| with_passwords);
            if password.is_none() && profile.auth == AuthMethod::Password {
                profile.auth = AuthMethod::Interactive;
            }
            let base = profile.name.clone();
            let mut replaced = None;
            for n in 1.. {
                profile.name = match n {
                    1 => base.clone(),
                    2 => format!("{base} ({})", app.name()),
                    _ => format!("{base} ({} {})", app.name(), n - 1),
                };
                let Some(old) = self.get(&profile.name) else {
                    break;
                };
                let same = same_server(old, &profile);
                if same || (overwrite && n == 1) {
                    replaced = Some((old.clone(), same));
                    break;
                }
            }
            let name = profile.name.clone();
            if let Some((old, same)) = &replaced {
                if !overwrite {
                    report.skipped.push(name);
                    continue;
                }
                profile.validate()?;
                self.remove(&old.name)?;
                // A stored password must not be sent to a different server.
                if password.is_none() {
                    if *same && old.auth == AuthMethod::Password {
                        profile.auth = AuthMethod::Password;
                    } else {
                        secrets.delete(&name)?;
                    }
                }
            }
            if locked_password && with_passwords && profile.auth != AuthMethod::Password {
                report.locked.push(name.clone());
            }
            self.add(profile)?;
            if let Some(pw) = password {
                secrets.set(&name, &pw)?;
                report.passwords += 1;
            }
            if replaced.is_some() {
                report.replaced.push(name);
            } else {
                report.added.push(name);
            }
        }
        Ok(report)
    }
}

fn same_server(a: &Profile, b: &Profile) -> bool {
    a.protocol == b.protocol
        && a.host.eq_ignore_ascii_case(&b.host)
        && a.effective_port() == b.effective_port()
        && a.user == b.user
}

/// Collects servers, giving them valid and unique profile names.
struct Builder {
    servers: Vec<Server>,
    unsupported: Vec<String>,
    names: HashSet<String>,
}

fn clean(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    s.trim().to_string()
}

impl Builder {
    fn new() -> Self {
        Self {
            servers: Vec::new(),
            unsupported: Vec::new(),
            names: HashSet::new(),
        }
    }

    fn push(&mut self, name: &str, folders: &[String], mut server: Server) {
        let group = folders
            .iter()
            .map(|f| clean(&f.replace('/', "-")))
            .filter(|f| !f.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        let group = (!group.is_empty()).then_some(group);
        let mut base = clean(name);
        if base.starts_with(crate::CREDENTIAL_SECRET_PREFIX) {
            base = base.replace(':', " ");
        }
        if base.is_empty() {
            base = server.profile.host.clone();
        }
        let mut unique = base.clone();
        if self.names.contains(&unique) {
            if let Some(g) = &group {
                unique = format!("{base} ({g})");
            }
        }
        let stem = unique.clone();
        let mut n = 2;
        while !self.names.insert(unique.clone()) {
            unique = format!("{stem} {n}");
            n += 1;
        }
        server.profile.name = unique;
        server.profile.group = group;
        if server.profile.validate().is_ok() {
            self.servers.push(server);
        } else {
            self.unsupported.push(server.profile.name);
        }
    }

    fn finish(self, app: ForeignApp) -> Foreign {
        Foreign {
            app,
            servers: self.servers,
            unsupported: self.unsupported,
        }
    }
}

// --- FileZilla ---------------------------------------------------------------

fn child_text<'a>(node: roxmltree::Node<'a, '_>, tag: &str) -> Option<&'a str> {
    node.children()
        .find(|c| c.has_tag_name(tag))
        .and_then(|c| c.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The text directly inside `node`: folder names, and site names of old
/// versions.
fn own_text(node: roxmltree::Node<'_, '_>) -> String {
    node.children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .map(str::trim)
        .collect()
}

fn parse_filezilla(text: &str) -> std::result::Result<Foreign, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    if !root.has_tag_name("FileZilla3") && !root.has_tag_name("FileZilla") {
        return Err("not a FileZilla site list".into());
    }
    let mut out = Builder::new();
    if let Some(servers) = root.children().find(|c| c.has_tag_name("Servers")) {
        filezilla_folder(servers, &mut Vec::new(), &mut out);
    }
    Ok(out.finish(ForeignApp::FileZilla))
}

fn filezilla_folder(node: roxmltree::Node<'_, '_>, folders: &mut Vec<String>, out: &mut Builder) {
    for child in node.children() {
        if child.has_tag_name("Folder") && folders.len() < 32 {
            folders.push(own_text(child));
            filezilla_folder(child, folders, out);
            folders.pop();
        } else if child.has_tag_name("Server") {
            filezilla_site(child, folders, out);
        }
    }
}

fn filezilla_site(node: roxmltree::Node<'_, '_>, folders: &[String], out: &mut Builder) {
    let name = child_text(node, "Name").map_or_else(|| own_text(node), String::from);
    let number = |tag| child_text(node, tag).and_then(|v| v.parse::<u32>().ok());
    let host = child_text(node, "Host").map(clean).unwrap_or_default();
    let protocol = match number("Protocol").unwrap_or(0) {
        // 0 is "FTP, with TLS if the server has it": keep the encryption.
        0 | 4 => Protocol::FtpsExplicit,
        1 => Protocol::Sftp,
        3 => Protocol::FtpsImplicit,
        6 => Protocol::Ftp,
        _ => {
            out.unsupported.push(clean(&name));
            return;
        }
    };
    let logon = number("Logontype").unwrap_or(0);
    let mut profile = Profile::new("", protocol, host, AuthMethod::Interactive);
    profile.port = number("Port")
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0 && *p != protocol.default_port());
    profile.user = child_text(node, "User").map(clean);
    profile.remote_dir = child_text(node, "RemoteDir").and_then(safe_path);
    let mut password = None;
    let mut locked_password = false;
    match logon {
        0 => {
            profile.user = None;
            // oxfer signs in anonymously when there is no user.
            profile.auth = AuthMethod::Agent;
        }
        1 | 4 => {
            if let Some(pass) = node.children().find(|c| c.has_tag_name("Pass")) {
                let raw = pass.text().unwrap_or_default();
                match pass.attribute("encoding") {
                    None => password = Some(raw.to_string()),
                    Some("base64") => {
                        password = base64::engine::general_purpose::STANDARD
                            .decode(raw.trim())
                            .ok()
                            .and_then(|b| String::from_utf8(b).ok());
                    }
                    Some(_) => locked_password = true,
                }
            }
        }
        5 => match child_text(node, "Keyfile") {
            Some(path) => profile.auth = AuthMethod::KeyFile { path: path.into() },
            None => profile.auth = AuthMethod::Agent,
        },
        _ => {}
    }
    let password = password.filter(|p| !p.is_empty()).map(Secret::new);
    if password.is_some() {
        profile.auth = AuthMethod::Password;
    }
    out.push(
        &name,
        folders,
        Server {
            profile,
            password,
            locked_password,
        },
    );
}

/// FileZilla's `RemoteDir`: `<type> <prefix length> [<prefix>] (<length>
/// <segment>)*`, e.g. `1 0 4 home 4 user` for `/home/user`. Only Unix paths.
fn safe_path(s: &str) -> Option<String> {
    let (kind, rest) = s.split_once(' ')?;
    if kind != "0" && kind != "1" {
        return None;
    }
    let mut rest = match rest.split_once(' ') {
        Some(("0", rest)) => rest,
        None if rest == "0" => return Some("/".into()),
        _ => return None,
    };
    let mut path = String::new();
    while !rest.is_empty() {
        let (len, tail) = rest.split_once(' ')?;
        let len: usize = len.parse().ok()?;
        let end = tail.char_indices().nth(len).map_or(tail.len(), |(i, _)| i);
        if tail[..end].chars().count() != len {
            return None;
        }
        path.push('/');
        path.push_str(&tail[..end]);
        rest = tail[end..].strip_prefix(' ').unwrap_or(&tail[end..]);
    }
    Some(path)
}

// --- WinSCP ------------------------------------------------------------------

type Values = BTreeMap<String, String>;
/// Section name (`Sessions\<escaped name>`) to its raw values.
type Sections = Vec<(String, Values)>;

fn ini_sections(text: &str) -> Sections {
    let mut sections: Sections = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((name.to_string(), Values::new()));
        } else if let Some(((_, values), (k, v))) = sections.last_mut().zip(line.split_once('=')) {
            values.insert(k.to_string(), v.to_string());
        }
    }
    sections
}

#[cfg(windows)]
fn registry_sections() -> Result<Sections> {
    use winreg::enums::{HKEY_CURRENT_USER, REG_DWORD};
    use winreg::RegKey;

    let fail = |source| Error::Io {
        path: WINSCP_REGISTRY.into(),
        source,
    };
    let root = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Martin Prikryl\WinSCP 2\Sessions")
        .map_err(fail)?;
    let mut sections = Sections::new();
    for name in root.enum_keys() {
        let name = name.map_err(fail)?;
        let key = root.open_subkey(&name).map_err(fail)?;
        let mut values = Values::new();
        for value in key.enum_values() {
            let (k, v) = value.map_err(fail)?;
            let text = if v.vtype == REG_DWORD {
                key.get_value::<u32, _>(&k).map(|n| n.to_string())
            } else {
                key.get_value::<String, _>(&k)
            };
            if let Ok(text) = text {
                values.insert(k, text);
            }
        }
        sections.push((format!("Sessions\\{name}"), values));
    }
    Ok(sections)
}

/// Undoes WinSCP's `%XX` escaping (UTF-8 if marked by a BOM).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| b.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    if let Some(utf8) = out.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(utf8).into_owned();
    }
    // Without the mark it is the Windows code page; Latin-1 is closest.
    String::from_utf8(out).unwrap_or_else(|e| e.into_bytes().iter().map(|&c| c as char).collect())
}

/// WinSCP's reversible password obfuscation (`Security.cpp`), keyed with user
/// and host name. `None` for master-password (AES) entries and damaged data.
fn winscp_password(hex: &str, key: &str) -> Option<String> {
    let mut bytes = (0..hex.len() / 2).map(|i| {
        let pair = hex.get(2 * i..2 * i + 2)?;
        u8::from_str_radix(pair, 16).ok().map(|b| !(b ^ 0xA3))
    });
    let mut next = || bytes.next().flatten();
    let flag = next()?;
    let len = if flag == 0xFF {
        match next()? {
            0 => usize::from(next()?),
            2 => usize::from(next()?) << 8 | usize::from(next()?),
            _ => return None,
        }
    } else {
        usize::from(flag)
    };
    for _ in 0..next()? {
        next()?;
    }
    let plain = (0..len).map(|_| next()).collect::<Option<Vec<u8>>>()?;
    let plain = String::from_utf8(plain).ok()?;
    if flag == 0xFF {
        plain.strip_prefix(key).map(String::from)
    } else {
        Some(plain)
    }
}

fn from_winscp(sections: Sections) -> Foreign {
    // Sessions store only what differs from the user's "Default Settings".
    let defaults = sections
        .iter()
        .find(|(n, _)| n == r"Sessions\Default%20Settings")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let mut out = Builder::new();
    for (section, own) in &sections {
        let Some(raw_name) = section.strip_prefix("Sessions\\") else {
            continue;
        };
        if raw_name == "Default%20Settings" {
            continue;
        }
        let mut values = defaults.clone();
        values.extend(own.clone());
        winscp_session(&unescape(raw_name), &values, &mut out);
    }
    out.finish(ForeignApp::WinScp)
}

fn winscp_session(full_name: &str, values: &Values, out: &mut Builder) {
    let text = |k: &str| values.get(k).map(|v| unescape(v)).unwrap_or_default();
    let number = |k: &str| values.get(k).and_then(|v| v.parse::<u32>().ok());
    // Workspaces are saved tabs, not sites.
    if number("IsWorkspace") == Some(1) || text("HostName").is_empty() {
        return;
    }
    let mut folders: Vec<String> = full_name.split('/').map(String::from).collect();
    let name = folders.pop().unwrap_or_default();

    // 1 is WinSCP's default: SFTP. SCP servers almost always offer SFTP too.
    let protocol = match number("FSProtocol").unwrap_or(1) {
        0..=2 => Protocol::Sftp,
        5 => match number("Ftps").unwrap_or(0) {
            0 => Protocol::Ftp,
            1 => Protocol::FtpsImplicit,
            _ => Protocol::FtpsExplicit,
        },
        _ => {
            out.unsupported.push(clean(&name));
            return;
        }
    };
    let mut user = text("UserName");
    let mut host = text("HostName");
    let key = format!("{user}{host}");
    if let Some((u, h)) = host.rsplit_once('@') {
        if user.is_empty() {
            (user, host) = (u.to_string(), h.to_string());
        }
    }
    let mut profile = Profile::new("", protocol, clean(&host), AuthMethod::Interactive);
    // WinSCP's default port is 22 and it omits defaults.
    let port = number("PortNumber").unwrap_or(22);
    profile.port = u16::try_from(port)
        .ok()
        .filter(|p| *p != 0 && *p != protocol.default_port());
    profile.user = Some(clean(&user)).filter(|u| !u.is_empty());
    profile.remote_dir = Some(clean(&text("RemoteDirectory"))).filter(|d| !d.is_empty());

    let stored = values.get("Password").filter(|p| !p.is_empty());
    let password = values
        .get("PasswordPlain")
        .map(|p| unescape(p))
        .or_else(|| stored.and_then(|p| winscp_password(p, &key)))
        .filter(|p| !p.is_empty());
    let locked_password = password.is_none() && stored.is_some();
    let key_file = text("PublicKeyFile");
    if !key_file.is_empty() {
        profile.auth = AuthMethod::KeyFile {
            path: key_file.into(),
        };
    } else if password.is_some() {
        profile.auth = AuthMethod::Password;
    }
    // With a key file the saved password is of no use.
    let password = password
        .filter(|_| profile.auth == AuthMethod::Password)
        .map(Secret::new);

    if number("Tunnel") == Some(1) && protocol == Protocol::Sftp {
        let jump_host = text("TunnelHostName");
        if !jump_host.is_empty() {
            let mut jump = text("TunnelUserName");
            if !jump.is_empty() {
                jump.push('@');
            }
            jump.push_str(&jump_host);
            if let Some(p) = number("TunnelPortNumber").filter(|p| *p != 22) {
                jump.push_str(&format!(":{p}"));
            }
            profile.proxy_jump = Some(clean(&jump));
        }
    }
    out.push(
        &name,
        &folders,
        Server {
            profile,
            password,
            locked_password,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryStore;

    const FILEZILLA: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<FileZilla3 version="3.67.0" platform="mac">
  <Servers>
    <Server>
      <Host>web.example.com</Host><Port>22</Port><Protocol>1</Protocol>
      <User>deploy</User><Pass encoding="base64">czNjcmV0IMOk</Pass><Logontype>1</Logontype>
      <Name>Web</Name><RemoteDir>1 0 3 var 7 www dir</RemoteDir>
    </Server>
    <Folder expanded="1">Customers
      <Folder expanded="0">ACME / Co
        <Server>
          <Host>ftp.example.com</Host><Port>2121</Port><Protocol>0</Protocol>
          <User>bob</User><Pass encoding="crypt" pubkey="x">abc</Pass><Logontype>1</Logontype>
          <Name>Web</Name>
        </Server>
        <Server>
          <Host>key.example.com</Host><Port>2200</Port><Protocol>1</Protocol>
          <User>ci</User><Keyfile>/home/u/.ssh/id.ppk</Keyfile><Logontype>5</Logontype>Old style</Server>
      </Folder>
    </Folder>
    <Server><Host>mirror.example.com</Host><Protocol>6</Protocol><Logontype>0</Logontype><Name>Mirror</Name></Server>
    <Server><Host>s3.example.com</Host><Protocol>7</Protocol><Name>Bucket</Name></Server>
  </Servers>
</FileZilla3>"#;

    fn read(text: &str) -> Foreign {
        parse(text).unwrap().expect("recognized")
    }

    fn server<'a>(f: &'a Foreign, name: &str) -> &'a Server {
        f.servers
            .iter()
            .find(|s| s.profile.name == name)
            .unwrap_or_else(|| panic!("no {name}: {:?}", f.servers))
    }

    #[test]
    fn filezilla_sites() {
        let f = read(FILEZILLA);
        assert_eq!(f.app, ForeignApp::FileZilla);
        assert_eq!(f.unsupported, ["Bucket"]);
        assert_eq!(f.servers.len(), 4);

        let web = server(&f, "Web");
        assert_eq!(web.profile.protocol, Protocol::Sftp);
        assert_eq!(web.profile.port, None);
        assert_eq!(web.profile.remote_dir.as_deref(), Some("/var/www dir"));
        assert_eq!(web.profile.auth, AuthMethod::Password);
        assert_eq!(web.password.as_ref().unwrap().expose(), "s3cret ä");

        let ftp = server(&f, "Web (Customers/ACME - Co)");
        assert_eq!(ftp.profile.group.as_deref(), Some("Customers/ACME - Co"));
        assert_eq!(ftp.profile.protocol, Protocol::FtpsExplicit);
        assert_eq!(ftp.profile.port, Some(2121));
        assert!(ftp.password.is_none() && ftp.locked_password);
        assert_eq!(ftp.profile.auth, AuthMethod::Interactive);

        let key = server(&f, "Old style");
        assert_eq!(
            key.profile.auth,
            AuthMethod::KeyFile {
                path: "/home/u/.ssh/id.ppk".into()
            }
        );
        let anon = server(&f, "Mirror");
        assert_eq!(anon.profile.protocol, Protocol::Ftp);
        assert_eq!(anon.profile.user, None);
    }

    #[test]
    fn filezilla_remote_dirs() {
        assert_eq!(safe_path("1 0").as_deref(), Some("/"));
        assert_eq!(safe_path("1 0 4 home 2 öä").as_deref(), Some("/home/öä"));
        for bad in ["", "1", "1 0 9 short", "1 0 x y", "3 2 C: 1 a"] {
            assert_eq!(safe_path(bad), None, "{bad:?}");
        }
    }

    // Generated with a port of `EncryptPassword` from WinSCP's Security.cpp,
    // key `userexample.com` (user + host), password `p@ss wörd`.
    const OBFUSCATED: &str =
        "A35C45587CDE60A1292F392E39243D312C3039723F33312C1C2F2F7C2B9FEA2E38BAAD9E376CA5529B815DB8D42968FE5357";

    fn winscp_ini() -> String {
        format!(
            "\u{feff}[Configuration\\Interface]\r\n\
             Theme=1\r\n\
             [Sessions\\Default%20Settings]\r\n\
             RemoteDirectory=/srv\r\n\
             [Sessions\\Work/My%20Server]\r\n\
             HostName=example.com\r\n\
             UserName=user\r\n\
             Password={OBFUSCATED}\r\n\
             Tunnel=1\r\n\
             TunnelHostName=bastion.example.com\r\n\
             TunnelUserName=ops\r\n\
             TunnelPortNumber=2200\r\n\
             [Sessions\\%EF%BB%BFB%C3%BCro]\r\n\
             HostName=ftp.example.com\r\n\
             FSProtocol=5\r\n\
             Ftps=1\r\n\
             PortNumber=990\r\n\
             RemoteDirectory=/in%20box\r\n\
             [Sessions\\plain-ftp]\r\n\
             HostName=old.example.com\r\n\
             FSProtocol=5\r\n\
             PortNumber=21\r\n\
             Password=A35C41\r\n\
             [Sessions\\key]\r\n\
             HostName=root@key.example.com\r\n\
             PublicKeyFile=C:%5Ckeys%5Cid.ppk\r\n\
             [Sessions\\dav]\r\n\
             HostName=dav.example.com\r\n\
             FSProtocol=6\r\n"
        )
    }

    #[test]
    fn winscp_sites() {
        let f = read(&winscp_ini());
        assert_eq!(f.app, ForeignApp::WinScp);
        assert_eq!(f.unsupported, ["dav"]);
        assert_eq!(f.servers.len(), 4);

        let s = server(&f, "My Server");
        assert_eq!(s.profile.group.as_deref(), Some("Work"));
        assert_eq!(s.profile.protocol, Protocol::Sftp);
        assert_eq!(s.profile.port, None);
        assert_eq!(s.profile.remote_dir.as_deref(), Some("/srv"));
        assert_eq!(s.password.as_ref().unwrap().expose(), "p@ss wörd");
        assert_eq!(
            s.profile.proxy_jump.as_deref(),
            Some("ops@bastion.example.com:2200")
        );

        let office = server(&f, "Büro");
        assert_eq!(office.profile.protocol, Protocol::FtpsImplicit);
        assert_eq!(office.profile.port, None);
        assert_eq!(office.profile.remote_dir.as_deref(), Some("/in box"));

        let old = server(&f, "plain-ftp");
        assert_eq!(old.profile.protocol, Protocol::Ftp);
        assert!(old.password.is_none() && old.locked_password);

        let key = server(&f, "key");
        assert_eq!(key.profile.user.as_deref(), Some("root"));
        assert_eq!(key.profile.host, "key.example.com");
        assert_eq!(
            key.profile.auth,
            AuthMethod::KeyFile {
                path: r"C:\keys\id.ppk".into()
            }
        );
    }

    #[test]
    fn wrong_key_or_damaged_password_is_rejected() {
        assert_eq!(winscp_password(OBFUSCATED, "otherexample.com"), None);
        for bad in ["", "A3", "zz", "A35C", &OBFUSCATED[..20]] {
            assert_eq!(winscp_password(bad, "userexample.com"), None, "{bad:?}");
        }
    }

    #[test]
    fn other_files_are_not_claimed() {
        assert!(parse("[[profiles]]\nname = \"a\"\n").unwrap().is_none());
        assert!(parse("").unwrap().is_none());
        assert!(parse("<html></html>").is_err());
    }

    #[test]
    fn import_stores_passwords_and_keeps_existing_profiles() {
        let secrets = MemoryStore::default();
        let mut cfg = Config::default();
        cfg.add(Profile::new(
            "Web",
            Protocol::Sftp,
            "unrelated.example.com",
            AuthMethod::Password,
        ))
        .unwrap();
        secrets.set("Web", &Secret::new("keep")).unwrap();

        let r = cfg
            .import_foreign(read(FILEZILLA), &secrets, true, false)
            .unwrap();
        assert_eq!(r.added[0], "Web (FileZilla)");
        assert_eq!((r.added.len(), r.passwords), (4, 1));
        assert_eq!(r.locked, ["Web (Customers/ACME - Co)"]);
        assert_eq!(secrets.get("Web").unwrap().unwrap().expose(), "keep");
        assert_eq!(
            secrets.get("Web (FileZilla)").unwrap().unwrap().expose(),
            "s3cret ä"
        );

        // a second run changes nothing
        let r = cfg
            .import_foreign(read(FILEZILLA), &secrets, true, false)
            .unwrap();
        assert_eq!((r.added.len(), r.skipped.len()), (0, 4));

        // overwriting another server drops its password
        let r = cfg
            .import_foreign(read(FILEZILLA), &secrets, false, true)
            .unwrap();
        assert_eq!((r.added.len(), r.replaced.len()), (0, 4));
        assert!(secrets.get("Web").unwrap().is_none());
        assert_eq!(cfg.get("Web").unwrap().auth, AuthMethod::Interactive);
    }

    #[test]
    fn overwrite_without_passwords_keeps_the_stored_one_for_the_same_server() {
        let secrets = MemoryStore::default();
        let mut cfg = Config::default();
        cfg.import_foreign(read(FILEZILLA), &secrets, true, false)
            .unwrap();
        cfg.import_foreign(read(FILEZILLA), &secrets, false, true)
            .unwrap();
        assert_eq!(cfg.get("Web").unwrap().auth, AuthMethod::Password);
        assert!(secrets.get("Web").unwrap().is_some());
    }
}
