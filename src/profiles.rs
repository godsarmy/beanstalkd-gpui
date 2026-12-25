use std::{
    collections::HashMap,
    fs, io,
    net::Ipv6Addr,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
}

impl Profile {
    pub fn validated_name(name: &str) -> Result<&str, String> {
        let name = name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("Enter a connection name.".into());
        }
        Ok(name)
    }

    pub fn from_fields(name: &str, host: &str, port: &str) -> Result<Self, String> {
        let name = Self::validated_name(name)?;
        let host = Self::validated_host(host)?;
        let port = Self::validated_port(port)?;
        Ok(Self {
            name: name.into(),
            host: host.into(),
            port,
        })
    }

    pub fn validated_host(host: &str) -> Result<&str, String> {
        let host = host.trim();
        let host = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .filter(|host| host.parse::<Ipv6Addr>().is_ok())
            .unwrap_or(host);
        if host.parse::<Ipv6Addr>().is_err()
            && (host.is_empty()
                || !host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte)))
        {
            return Err("Enter a hostname or IP address in Host and put the port in Port.".into());
        }
        Ok(host)
    }

    pub fn validated_port(port: &str) -> Result<u16, String> {
        port.trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| "Enter a port from 1 to 65535.".to_string())
    }

    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityTimezone {
    #[default]
    Utc,
    Local,
}

pub const DEFAULT_REFRESH_SECONDS: u32 = 5;

fn default_refresh_seconds() -> u32 {
    DEFAULT_REFRESH_SECONDS
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profiles {
    pub entries: Vec<Profile>,
    pub active: Option<usize>,
    #[serde(default)]
    pub recent: Vec<usize>,
    #[serde(default)]
    sent_tubes: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub appearance: Appearance,
    #[serde(default)]
    pub activity_timezone: ActivityTimezone,
    #[serde(default = "default_refresh_seconds")]
    pub refresh_seconds: u32,
}

impl Default for Profiles {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            active: None,
            recent: Vec::new(),
            sent_tubes: HashMap::new(),
            appearance: Appearance::System,
            activity_timezone: ActivityTimezone::default(),
            refresh_seconds: DEFAULT_REFRESH_SECONDS,
        }
    }
}

impl Profiles {
    pub fn active_profile(&self) -> Option<&Profile> {
        self.active.and_then(|index| self.entries.get(index))
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.active = index;
        if let Some(index) = index {
            self.record_recent(index);
        }
    }

    fn record_recent(&mut self, index: usize) {
        self.recent.retain(|previous| *previous != index);
        self.recent.insert(0, index);
        self.recent.truncate(3);
    }

    pub fn recent_sent_tubes(&self, address: &str) -> &[String] {
        self.sent_tubes.get(address).map_or(&[], Vec::as_slice)
    }

    pub fn record_sent_tube(&mut self, address: &str, tube: String) {
        let tubes = self.sent_tubes.entry(address.to_owned()).or_default();
        tubes.retain(|previous| *previous != tube);
        tubes.insert(0, tube);
        tubes.truncate(5);
    }

    pub fn add_profile(&mut self, profile: Profile) -> Result<(), String> {
        self.check_unique_name(&profile.name, None)?;
        self.entries.push(profile);
        self.active = Some(self.entries.len() - 1);
        Ok(())
    }

    pub fn rename_profile(&mut self, index: usize, name: &str) -> Result<(), String> {
        let name = Profile::validated_name(name)?;
        self.check_unique_name(name, Some(index))?;
        self.entries[index].name = name.to_owned();
        Ok(())
    }

    fn check_unique_name(&self, name: &str, except: Option<usize>) -> Result<(), String> {
        if self
            .entries
            .iter()
            .enumerate()
            .any(|(index, entry)| Some(index) != except && entry.name.eq_ignore_ascii_case(name))
        {
            return Err("A connection with this name already exists.".into());
        }
        Ok(())
    }
}

pub fn config_path() -> Result<PathBuf, String> {
    if let Some(directory) = std::env::var_os("BEANSTALKD_GPUI_CONFIG_DIR") {
        return Ok(PathBuf::from(directory).join("connections.json"));
    }
    dirs::config_dir()
        .map(|dir| dir.join("beanstalkd-gpui").join("connections.json"))
        .ok_or_else(|| "Could not locate the user configuration directory.".into())
}

pub fn load(path: &Path) -> Result<Profiles, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Profiles::default()),
        Err(error) => return Err(error.to_string()),
    };
    let stored: Profiles =
        serde_json::from_reader(io::BufReader::new(file)).map_err(|error| error.to_string())?;

    let mut profiles = Profiles::default();
    for profile in stored.entries {
        let entry = Profile::from_fields(&profile.name, &profile.host, &profile.port.to_string())?;
        profiles.add_profile(entry)?;
    }
    if stored
        .active
        .is_some_and(|index| index >= profiles.entries.len())
    {
        return Err("The last-used connection no longer exists.".into());
    }
    for index in stored.recent.into_iter().rev() {
        if index < profiles.entries.len() {
            profiles.record_recent(index);
        }
    }
    profiles.select(stored.active);
    for (address, tubes) in stored.sent_tubes {
        for tube in tubes.into_iter().rev() {
            if crate::server::valid_tube_name(&tube) {
                profiles.record_sent_tube(&address, tube);
            }
        }
    }
    profiles.appearance = stored.appearance;
    profiles.activity_timezone = stored.activity_timezone;
    if stored.refresh_seconds > 0 {
        profiles.refresh_seconds = stored.refresh_seconds;
    }
    Ok(profiles)
}

pub fn save(path: &Path, profiles: &Profiles) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| "Could not locate the configuration directory.".to_string())?;
    fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir).map_err(|error| error.to_string())?;
    serde_json::to_writer_pretty(&mut temporary, profiles).map_err(|error| error.to_string())?;
    temporary.persist(path).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_connection_fields_and_formats_ipv6() {
        let profile = Profile::from_fields(" Local ", "[::1]", "11300").unwrap();
        assert_eq!(profile.name, "Local");
        assert_eq!(profile.host, "::1");
        assert_eq!(profile.address(), "[::1]:11300");
        assert!(Profile::from_fields("", "localhost", "11300").is_err());
        assert!(Profile::from_fields("Local", "localhost:11300", "11300").is_err());
        assert!(Profile::from_fields("Local", "[localhost]", "11300").is_err());
        assert!(Profile::from_fields("Local", "localhost", "0").is_err());
        assert!(Profile::from_fields("Local", "localhost", "65536").is_err());
    }

    #[test]
    fn persists_the_last_five_distinct_sent_tubes_per_server() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        let mut profiles = Profiles::default();
        for tube in ["a", "b", "c", "d", "e", "f", "c"] {
            profiles.record_sent_tube("localhost:11300", tube.into());
        }
        profiles.record_sent_tube("localhost:11301", "other".into());
        save(&path, &profiles).unwrap();

        let restored = load(&path).unwrap();
        assert_eq!(
            restored.recent_sent_tubes("localhost:11300"),
            ["c", "f", "e", "d", "b"]
        );
        assert_eq!(restored.recent_sent_tubes("localhost:11301"), ["other"]);
        assert!(restored.recent_sent_tubes("localhost:11302").is_empty());
    }

    #[test]
    fn records_three_distinct_recent_profiles() {
        let mut profiles = Profiles::default();
        for port in 11300..11304 {
            let profile =
                Profile::from_fields(&format!("Queue {port}"), "localhost", &port.to_string())
                    .unwrap();
            profiles.add_profile(profile).unwrap();
            profiles.select(profiles.active);
        }
        assert_eq!(profiles.recent, [3, 2, 1]);
        profiles.select(Some(2));
        profiles.select(None);
        assert_eq!(profiles.recent, [2, 3, 1]);
    }

    #[test]
    fn reloads_profiles_older_than_the_recent_shortcuts() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("connections.json");
        let mut profiles = Profiles::default();
        for index in 0..4 {
            let profile =
                Profile::from_fields(&format!("Server {index}"), "127.0.0.1", "11300").unwrap();
            profiles.add_profile(profile).unwrap();
            profiles.select(Some(index));
        }
        save(&path, &profiles).unwrap();
        let restored = load(&path).unwrap();
        assert_eq!(restored.entries.len(), 4);
        assert_eq!(restored.entries[0].name, "Server 0");
        assert_eq!(restored.recent, [3, 2, 1]);
        assert_eq!(restored.active, Some(3));
    }

    #[test]
    fn restores_appearance_and_defaults_for_existing_configs() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("connections.json");
        fs::write(&path, r#"{"entries":[],"active":null}"#).unwrap();
        let mut profiles = load(&path).unwrap();
        assert_eq!(profiles.appearance, Appearance::System);
        assert_eq!(profiles.activity_timezone, ActivityTimezone::Utc);
        assert_eq!(profiles.refresh_seconds, 5);
        profiles.appearance = Appearance::Dark;
        profiles.activity_timezone = ActivityTimezone::Local;
        profiles.refresh_seconds = 12;
        save(&path, &profiles).unwrap();
        let restored = load(&path).unwrap();
        assert_eq!(restored.appearance, Appearance::Dark);
        assert_eq!(restored.activity_timezone, ActivityTimezone::Local);
        assert_eq!(restored.refresh_seconds, 12);
    }

    #[test]
    fn persists_renames_without_changing_the_address_or_active_profile() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("app").join("connections.json");
        let mut profiles = load(&path).unwrap();
        let local = Profile::from_fields("Local", "localhost", "11300").unwrap();
        let remote = Profile::from_fields("Remote", "queue.example.org", "12345").unwrap();
        profiles.add_profile(local.clone()).unwrap();
        profiles.add_profile(remote.clone()).unwrap();
        profiles.active = Some(0);
        save(&path, &profiles).unwrap();
        assert_eq!(load(&path).unwrap().active_profile(), Some(&local));

        profiles.select(Some(1));
        profiles.select(Some(0));
        profiles.rename_profile(1, "Remote queue").unwrap();
        assert!(profiles.rename_profile(1, "local").is_err());
        save(&path, &profiles).unwrap();
        let restored = load(&path).unwrap();
        assert_eq!(restored.active_profile(), Some(&local));
        assert_eq!(restored.recent, [0, 1]);
        assert_eq!(restored.entries[1].name, "Remote queue");
        assert_eq!(restored.entries[1].address(), remote.address());
    }
}
