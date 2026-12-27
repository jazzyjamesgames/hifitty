//! Plex sign-in, server discovery, library queries and playback reporting.
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::Duration,
};
use ureq::Agent;

pub type Headers = Vec<(String, String)>;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Config {
    pub client_id: String,
    pub token: Option<String>,
    pub server_id: Option<String>,
    pub volume: Option<u8>,
    /// How many upcoming songs to download, and how much memory they may use.
    pub ahead_songs: Option<usize>,
    pub ahead_mb: Option<u64>,
}

impl Config {
    fn path() -> Result<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .context("neither XDG_CONFIG_HOME nor HOME is set")?;
        Ok(base.join("plextui/config.json"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        let mut cfg: Config = match fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s)
                .with_context(|| format!("{} is not valid", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(e) => return Err(e).with_context(|| path.display().to_string()),
        };
        if cfg.client_id.is_empty() {
            cfg.client_id = format!("plextui-{:032x}", rand::random::<u128>());
        }
        Ok(cfg)
    }

    /// The file holds an account token, so it is only ever readable by its owner.
    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        let _ = fs::remove_file(&tmp);
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Track {
    pub key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_key: String,
    pub duration_ms: u64,
    pub part: Option<String>,
    pub container: String,
    pub codec: String,
    pub kbps: u64,
    pub year: Option<u64>,
    /// Server path of the album cover.
    pub thumb: Option<String>,
}

impl Track {
    fn parse(v: &Value) -> Option<Track> {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let media = &v["Media"][0];
        let track_artist = s("originalTitle");
        Some(Track {
            key: v["ratingKey"].as_str()?.to_string(),
            title: s("title"),
            artist: if track_artist.is_empty() { s("grandparentTitle") } else { track_artist },
            album: s("parentTitle"),
            album_key: s("parentRatingKey"),
            duration_ms: v["duration"].as_u64().unwrap_or(0),
            part: media["Part"][0]["key"].as_str().map(String::from),
            container: media["container"].as_str().unwrap_or("").to_string(),
            codec: media["audioCodec"].as_str().unwrap_or("").to_string(),
            kbps: media["bitrate"].as_u64().unwrap_or(0),
            year: v["parentYear"].as_u64(),
            thumb: ["parentThumb", "thumb", "grandparentThumb"]
                .iter()
                .find_map(|k| v[k].as_str().filter(|s| !s.is_empty()).map(String::from)),
        })
    }
}

/// A playlist or an album: something with songs in it.
#[derive(Clone, Debug, Default)]
pub struct Collection {
    pub key: String,
    pub title: String,
    pub is_album: bool,
    pub artist: String,
    pub year: Option<u64>,
    pub count: u64,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Stream {
    pub url: String,
    pub headers: Headers,
    pub ext: Option<String>,
}

pub fn agent() -> Agent {
    // Only the first call has an effect.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    #[allow(deprecated)] // No post-quantum support, but it runs everywhere.
    let _ = rustls::crypto::ring::default_provider().install_default();
    Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        // The token travels in a custom header, which must never follow a redirect elsewhere.
        .max_redirects(0)
        .build()
        .into()
}

fn headers(client_id: &str, token: Option<&str>) -> Headers {
    let mut h: Headers = [
        ("Accept", "application/json"),
        ("X-Plex-Client-Identifier", client_id),
        ("X-Plex-Product", "plextui"),
        ("X-Plex-Version", env!("CARGO_PKG_VERSION")),
        ("X-Plex-Platform", "Linux"),
        ("X-Plex-Device", "Terminal"),
        ("X-Plex-Device-Name", "plextui"),
        ("X-Plex-Provides", "player"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .to_vec();
    if let Some(t) = token {
        h.push(("X-Plex-Token".into(), t.into()));
    }
    h
}

fn get_json(agent: &Agent, url: &str, q: &[(&str, &str)], h: &Headers) -> Result<Value> {
    let mut r = agent.get(url);
    for (k, v) in h {
        r = r.header(k, v);
    }
    for (k, v) in q {
        r = r.query(k, v);
    }
    let body = r.call()?.body_mut().with_config().limit(256 << 20).read_to_string()?;
    Ok(serde_json::from_str(&body)?)
}

/// Sign in with a short code, so no browser is needed on this machine.
pub fn sign_in(cfg: &mut Config) -> Result<()> {
    let agent = agent();
    let h = headers(&cfg.client_id, None);
    let mut r = agent.post("https://plex.tv/api/v2/pins");
    for (k, v) in &h {
        r = r.header(k, v);
    }
    let pin: Value = r.send_empty()?.body_mut().read_json()?;
    let id = pin["id"].as_u64().context("plex.tv did not return a sign-in code")?;
    let code = pin["code"].as_str().context("plex.tv did not return a sign-in code")?;
    println!("\n  On any device, open  https://plex.tv/link");
    println!("  and enter this code:  {code}\n");
    println!("  Waiting... (Ctrl-C to cancel)");
    let url = format!("https://plex.tv/api/v2/pins/{id}");
    let mut failures = 0;
    for _ in 0..450 {
        thread::sleep(Duration::from_secs(2));
        match get_json(&agent, &url, &[], &h) {
            Ok(v) => {
                failures = 0;
                if let Some(t) = v["authToken"].as_str().filter(|t| !t.is_empty()) {
                    cfg.token = Some(t.to_string());
                    return cfg.save();
                }
            }
            Err(e) if failures >= 5 => return Err(e.context("sign-in failed or the code expired")),
            Err(_) => failures += 1,
        }
    }
    bail!("the code expired; run plextui again for a new one")
}

#[derive(Clone)]
pub struct Plex {
    agent: Agent,
    base: String,
    headers: Headers,
    pub server_name: String,
    sections: Vec<String>,
}

pub struct Server {
    pub name: String,
    pub id: String,
    token: String,
    uris: Vec<String>,
}

pub fn servers(cfg: &Config) -> Result<Vec<Server>> {
    let v = get_json(
        &agent(),
        "https://plex.tv/api/v2/resources",
        &[("includeHttps", "1"), ("includeRelay", "1")],
        &headers(&cfg.client_id, cfg.token.as_deref()),
    )?;
    let mut out: Vec<(bool, Server)> = vec![];
    for r in v.as_array().context("unexpected answer from plex.tv")? {
        if !r["provides"].as_str().unwrap_or("").split(',').any(|p| p == "server") {
            continue;
        }
        let mut conns: Vec<(u8, String)> = r["connections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let rank = match (c["relay"].as_bool(), c["local"].as_bool()) {
                    (Some(true), _) => 2,
                    (_, Some(true)) => 0,
                    _ => 1,
                };
                Some((rank, c["uri"].as_str()?.to_string()))
            })
            .collect();
        conns.sort_by_key(|c| c.0);
        out.push((
            r["owned"].as_bool().unwrap_or(false),
            Server {
                name: r["name"].as_str().unwrap_or("Plex").into(),
                id: r["clientIdentifier"].as_str().unwrap_or("").into(),
                token: r["accessToken"].as_str().or(cfg.token.as_deref()).unwrap_or("").into(),
                uris: conns.into_iter().map(|c| c.1).collect(),
            },
        ));
    }
    out.sort_by_key(|(owned, _)| !owned);
    Ok(out.into_iter().map(|s| s.1).collect())
}

impl Plex {
    pub fn connect(cfg: &Config, s: &Server) -> Result<Plex> {
        // Try every address at once, then take the best-ranked one that answers.
        let (tx, rx) = mpsc::channel();
        for (i, uri) in s.uris.iter().cloned().enumerate() {
            let (tx, h) = (tx.clone(), headers(&cfg.client_id, None));
            let id = s.id.clone();
            thread::spawn(move || {
                let ok = get_json(&agent(), &format!("{uri}/identity"), &[], &h)
                    .is_ok_and(|v| v["MediaContainer"]["machineIdentifier"] == id.as_str());
                let _ = tx.send((i, ok));
            });
        }
        drop(tx);
        let mut state = vec![None; s.uris.len()];
        while let Ok((i, ok)) = rx.recv() {
            state[i] = Some(ok);
            if let Some(best) = state.iter().position(|s| *s != Some(false)) {
                if state[best] == Some(true) {
                    return Plex::direct(cfg, &s.uris[best], &s.token, &s.name);
                }
            }
        }
        bail!("could not reach the server \"{}\" at any of its {} addresses", s.name, s.uris.len())
    }

    pub fn direct(cfg: &Config, base: &str, token: &str, name: &str) -> Result<Plex> {
        let mut p = Plex {
            agent: agent(),
            base: base.trim_end_matches('/').into(),
            headers: headers(&cfg.client_id, Some(token)),
            server_name: name.into(),
            sections: vec![],
        };
        let v = p.get("/library/sections", &[])?;
        p.sections = list(&v, "Directory")
            .filter(|d| d["type"] == "artist")
            .filter_map(|d| d["key"].as_str().map(String::from))
            .collect();
        if p.sections.is_empty() {
            bail!("\"{name}\" has no music library that this account can see");
        }
        Ok(p)
    }

    fn get(&self, path: &str, q: &[(&str, &str)]) -> Result<Value> {
        get_json(&self.agent, &format!("{}{path}", self.base), q, &self.headers)
    }

    pub fn playlists(&self) -> Result<Vec<Collection>> {
        let v = self.get("/playlists", &[("playlistType", "audio")])?;
        Ok(list(&v, "Metadata")
            .filter_map(|p| {
                Some(Collection {
                    key: p["ratingKey"].as_str()?.into(),
                    title: p["title"].as_str().unwrap_or("").into(),
                    count: p["leafCount"].as_u64().unwrap_or(0),
                    duration_ms: p["duration"].as_u64().unwrap_or(0),
                    ..Default::default()
                })
            })
            .collect())
    }

    /// Every album, by artist and then year.
    pub fn albums(&self) -> Result<Vec<Collection>> {
        let mut out = vec![];
        for s in &self.sections {
            let q = [("type", "9"), ("sort", "artist.titleSort,year")];
            for a in self.pages(&format!("/library/sections/{s}/all"), &q)? {
                let text = |k: &str| a[k].as_str().unwrap_or("").to_string();
                out.push(Collection {
                    key: text("ratingKey"),
                    title: text("title"),
                    is_album: true,
                    artist: text("parentTitle"),
                    year: a["year"].as_u64(),
                    count: a["leafCount"].as_u64().unwrap_or(0),
                    duration_ms: 0,
                });
            }
        }
        Ok(out)
    }

    pub fn tracks(&self, c: &Collection) -> Result<Vec<Track>> {
        let path = if c.is_album {
            format!("/library/metadata/{}/children", c.key)
        } else {
            format!("/playlists/{}/items", c.key)
        };
        let items = self.pages(&path, &[])?;
        Ok(items.iter().filter(|m| m["type"] == "track").filter_map(Track::parse).collect())
    }

    /// Fetch a long list a page at a time.
    fn pages(&self, path: &str, q: &[(&str, &str)]) -> Result<Vec<Value>> {
        let mut out: Vec<Value> = vec![];
        loop {
            let start = out.len().to_string();
            let mut q = q.to_vec();
            q.extend([("X-Plex-Container-Start", start.as_str()), ("X-Plex-Container-Size", "500")]);
            let v = self.get(path, &q)?;
            let before = out.len();
            out.extend(list(&v, "Metadata").cloned());
            let total = v["MediaContainer"]["totalSize"].as_u64().unwrap_or(0) as usize;
            if out.len() == before || out.len() >= total {
                return Ok(out);
            }
        }
    }

    /// Songs matching by relevance first, then by title, then everything by a matching artist.
    pub fn search(&self, query: &str) -> Result<Vec<Track>> {
        let mut calls: Vec<(String, Vec<(&str, &str)>)> = vec![];
        for s in &self.sections {
            calls.push(("/hubs/search".into(), vec![("query", query), ("sectionId", s), ("limit", "50")]));
        }
        for field in ["title", "artist.title"] {
            for s in &self.sections {
                calls.push((
                    format!("/library/sections/{s}/all"),
                    vec![
                        ("type", "10"),
                        (field, query),
                        ("X-Plex-Container-Start", "0"),
                        ("X-Plex-Container-Size", "200"),
                    ],
                ));
            }
        }
        let results: Vec<Result<Value>> = thread::scope(|sc| {
            let hs: Vec<_> = calls.iter().map(|(p, q)| sc.spawn(move || self.get(p, q))).collect();
            hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow!("search failed")))).collect()
        });
        let (mut seen, mut out, mut err, mut any) = (HashSet::new(), vec![], None, false);
        for r in results {
            match r {
                Ok(v) => {
                    any = true;
                    let hubs = list(&v, "Hub").filter(|h| h["type"] == "track");
                    let hub_items = hubs.flat_map(|h| h["Metadata"].as_array().into_iter().flatten());
                    for m in hub_items.chain(list(&v, "Metadata")) {
                        if let Some(t) = Track::parse(m).filter(|t| seen.insert(t.key.clone())) {
                            out.push(t);
                        }
                    }
                }
                Err(e) => err = Some(e),
            }
        }
        match err {
            Some(e) if !any => Err(e),
            _ => Ok(out),
        }
    }

    /// Ways to play a track, best first: the original file, then a server-side conversion.
    pub fn streams(&self, t: &Track) -> Vec<Stream> {
        let mut out = vec![];
        let undecodable = ["opus", "wma", "wmav2", "wmapro", "ape", "dsd", "musepack", "ac3", "eac3", "dca"];
        if let Some(part) = t.part.as_ref().filter(|_| !undecodable.contains(&t.codec.as_str())) {
            out.push(Stream {
                url: format!("{}{part}", self.base),
                headers: self.headers.clone(),
                ext: Some(t.container.clone()).filter(|c| !c.is_empty()),
            });
        }
        let mut headers = self.headers.clone();
        headers.push((
            "X-Plex-Client-Profile-Extra".into(),
            "add-transcode-target(type=musicProfile&context=streaming&protocol=http&container=mp3&audioCodec=mp3)".into(),
        ));
        out.push(Stream {
            url: format!(
                "{}/music/:/transcode/universal/start.mp3?path=%2Flibrary%2Fmetadata%2F{}&mediaIndex=0&partIndex=0&protocol=http&directPlay=0&directStream=0&musicBitrate=320&session={:016x}",
                self.base, t.key, rand::random::<u64>()
            ),
            headers,
            ext: Some("mp3".into()),
        });
        out
    }

    /// A cover, scaled by the server when it can, otherwise the original.
    pub fn cover(&self, thumb: &str) -> Result<image::DynamicImage> {
        let fetch = |path: &str, q: &[(&str, &str)]| -> Result<image::DynamicImage> {
            let mut r = self.agent.get(format!("{}{path}", self.base));
            for (k, v) in self.headers.iter().filter(|(k, _)| k != "Accept") {
                r = r.header(k, v);
            }
            for (k, v) in q {
                r = r.query(k, v);
            }
            let bytes = r.call()?.body_mut().with_config().limit(32 << 20).read_to_vec()?;
            Ok(image::load_from_memory(&bytes)?)
        };
        let q = [("url", thumb), ("width", "720"), ("height", "720"), ("minSize", "1"), ("upscale", "0")];
        fetch("/photo/:/transcode", &q).or_else(|_| fetch(thumb, &[]))
    }

    pub fn report(&self, key: &str, state: &str, time_ms: u64, duration_ms: u64) -> Result<()> {
        let mut r = self
            .agent
            .get(format!("{}/:/timeline", self.base))
            .query("ratingKey", key)
            .query("key", format!("/library/metadata/{key}"))
            .query("identifier", "com.plexapp.plugins.library")
            .query("state", state)
            .query("time", time_ms.to_string())
            .query("duration", duration_ms.to_string());
        for (k, v) in &self.headers {
            r = r.header(k, v);
        }
        r.call()?;
        Ok(())
    }
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> + use<'a> {
    v["MediaContainer"][key].as_array().into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the internet. Being refused for lack of a login still proves the encryption works.
    #[test]
    #[ignore]
    fn secure_connection_to_plex() {
        match agent().get("https://plex.tv/api/v2/resources").call() {
            Ok(_) | Err(ureq::Error::StatusCode(_)) => {}
            Err(e) => panic!("{e}"),
        }
    }
}
