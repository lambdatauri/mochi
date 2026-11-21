//! Opening a group in LightCraft by reference (ADR 0033).
//!
//! LightCraft offers a local JSON-lines control channel on a loopback port
//! when started with `--control PORT`. Mochi starts LightCraft that way,
//! remembers the port, and asks it to add the group's originals in place
//! (`library.import` with `mode: "add"`) into an album named after the
//! group inside a `Mochi` album folder. Photos LightCraft already has are
//! found by its own duplicate check and joined to the album. Originals are
//! never copied, moved, or changed, and Mochi never reads or writes
//! LightCraft's catalog files.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mochi_core::PathCodec;
use mochi_core::handoff::CHOSEN_IMAGES_COLLECTION;
use mochi_db::{GroupHandoff, HandoffLocation};
use mochi_platform::{
    NativePathCodec, display_path, find_lightcraft, lightcraft_library_dir, path_from_key,
    start_lightcraft,
};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};

use crate::commands::asset_ids;
use crate::ipc::{LightcraftDto, LightcraftProgressDto, OpenedInLightcraftDto};
use crate::shell::{AppState, CommandResult, parse_id, read};

/// The album folder Mochi's albums go in.
const ALBUM_FOLDER: &str = "Mochi";
/// LightCraft imports on its interface thread, so its window does not
/// respond during a request, and it gives a request 60 seconds. Each request
/// is sized from the previous one's pace to take about this long, short
/// enough that the desktop does not offer to force-quit LightCraft.
const TARGET_REQUEST: Duration = Duration::from_secs(2);
/// Files in the first request, before any pace is known.
const FIRST_BATCH: usize = 2;
/// At most this many files per request, and at most twice the previous
/// request's, so a pace measured on cached files cannot overrun the 60-second
/// limit when the files that follow must be read from a slow disk.
const MAX_BATCH: usize = 16;
/// Tells the interface how far a handoff has got.
const PROGRESS_EVENT: &str = "lightcraft-progress";
/// Where Mochi remembers the control port of the LightCraft it started.
const PORT_FILE: &str = "lightcraft-control-port";
/// How long a started LightCraft has to open its control channel.
const START_TIMEOUT: Duration = Duration::from_secs(45);
/// Longer than LightCraft's own 60-second limit for a request.
const REPLY_TIMEOUT: Duration = Duration::from_secs(90);

/// One group is sent at a time, over one connection.
static SENDING: Mutex<()> = Mutex::new(());
/// Set to stop the handoff in progress after its current request.
static CANCEL: AtomicBool = AtomicBool::new(false);

/// Why LightCraft could not take a request.
#[derive(Debug)]
pub enum ControlError {
    Io(io::Error),
    /// LightCraft answered with an error.
    Refused(String),
    /// The answer was not LightCraft's protocol.
    Malformed,
}

impl From<io::Error> for ControlError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// LightCraft's command registry, as reached through `engine.execute`.
pub trait Engine {
    fn execute(&mut self, command: &str, params: Value) -> Result<Value, ControlError>;
}

/// A connection to LightCraft's control channel on `127.0.0.1`.
pub struct ControlConnection {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    next_id: u64,
}

impl ControlConnection {
    pub fn connect(port: u16) -> io::Result<Self> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&address, Duration::from_millis(500))?;
        stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        Ok(Self {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
            next_id: 1,
        })
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, ControlError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = json!({"id": id, "method": method, "params": params}).to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        self.writer.flush()?;
        loop {
            let mut reply = String::new();
            if self.reader.read_line(&mut reply)? == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            let reply: Value = serde_json::from_str(&reply).map_err(|_| ControlError::Malformed)?;
            match reply.get("id").and_then(Value::as_u64) {
                Some(answered) if answered == id => {}
                // A reply to an earlier request this connection gave up on.
                Some(_) => continue,
                // The channel is closing (idle) and says why.
                None => {
                    return Err(ControlError::Refused(error_text(&reply)));
                }
            }
            return match reply.get("ok").and_then(Value::as_bool) {
                Some(true) => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
                Some(false) => Err(ControlError::Refused(error_text(&reply))),
                None => Err(ControlError::Malformed),
            };
        }
    }
}

fn error_text(reply: &Value) -> String {
    reply
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("no reason given")
        .to_owned()
}

impl Engine for ControlConnection {
    fn execute(&mut self, command: &str, params: Value) -> Result<Value, ControlError> {
        self.call(
            "engine.execute",
            json!({"command": command, "params": params}),
        )
    }
}

/// The library LightCraft has open, if any. Without one (another LightCraft
/// already holds it, or it is asking which to open) nothing can be added.
pub fn open_library(engine: &mut dyn Engine) -> Result<Option<PathBuf>, ControlError> {
    let info = engine.execute("library.info", json!({}))?;
    if info.get("persistent").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    Ok(info.get("path").and_then(Value::as_str).map(PathBuf::from))
}

/// Whether two names reach the same library folder.
fn same_folder(left: &Path, right: &Path) -> bool {
    left == right
        || matches!(
            (fs::canonicalize(left), fs::canonicalize(right)),
            (Ok(left), Ok(right)) if left == right
        )
}

/// Check that LightCraft has Mochi's own library open, never the user's
/// other libraries.
fn check_library(engine: &mut dyn Engine, library: &Path) -> Result<(), OpenError> {
    match open_library(engine)? {
        Some(open) if same_folder(&open, library) => Ok(()),
        Some(_) => Err(OpenError::OtherLibrary),
        None => Err(OpenError::NoLibrary),
    }
}

fn album_id(album: &Value) -> Option<u64> {
    album.get("id").and_then(Value::as_u64)
}

fn is_folder(album: &Value) -> bool {
    album.get("folder").and_then(Value::as_bool) == Some(true)
}

fn is_regular(album: &Value) -> bool {
    !is_folder(album) && album.get("smart").and_then(Value::as_bool) != Some(true)
}

fn named<'a>(albums: &'a Value, name: &str, wanted: fn(&Value) -> bool) -> Option<&'a Value> {
    albums
        .as_array()?
        .iter()
        .find(|album| album.get("name").and_then(Value::as_str) == Some(name) && wanted(album))
}

fn created(reply: Value) -> Result<u64, ControlError> {
    album_id(&reply).ok_or(ControlError::Malformed)
}

/// The album for `group_name` in the `Mochi` folder, created when missing.
/// The same group name always finds the same album.
pub fn group_album(engine: &mut dyn Engine, group_name: &str) -> Result<u64, ControlError> {
    let albums = engine.execute("albums.list", json!({}))?;
    let folder = named(&albums, ALBUM_FOLDER, is_folder);
    let folder_id = match folder.and_then(album_id) {
        Some(id) => id,
        None => created(engine.execute(
            "album.create",
            json!({"name": ALBUM_FOLDER, "folder": true}),
        )?)?,
    };
    let existing = folder
        .and_then(|folder| folder.get("children"))
        .and_then(|children| named(children, group_name, is_regular))
        .and_then(album_id);
    match existing {
        Some(id) => Ok(id),
        None => created(engine.execute(
            "album.create",
            json!({"name": group_name, "parent": folder_id}),
        )?),
    }
}

/// What LightCraft did with a group's files.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SendReport {
    /// Photos LightCraft added (or brought back from Recently Deleted).
    pub added: u64,
    /// Photos LightCraft already had, now in the album too.
    pub already_there: u64,
    /// Files LightCraft could not add.
    pub failed: u64,
    /// Stopped before every file was sent.
    pub cancelled: bool,
}

/// Files in the next request: what the previous request's pace fits in
/// [`TARGET_REQUEST`], at least one, at most twice the previous request and
/// [`MAX_BATCH`].
pub fn next_batch(previous: usize, took: Duration) -> usize {
    if previous == 0 {
        return FIRST_BATCH;
    }
    let ceiling = (previous * 2).min(MAX_BATCH);
    let per_file = took.as_secs_f64() / previous as f64;
    if per_file <= 0.0 {
        return ceiling;
    }
    ((TARGET_REQUEST.as_secs_f64() / per_file) as usize).clamp(1, ceiling)
}

fn ids(report: &Value, key: &str) -> Vec<u64> {
    report
        .get(key)
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default()
}

fn count(report: &Value, key: &str) -> u64 {
    report
        .get(key)
        .and_then(Value::as_array)
        .map_or(0, |items| items.len() as u64)
}

/// Add `paths` in place to LightCraft and gather them in the group's album.
/// `progress` hears how many files have been handled after each request,
/// and stops the handoff by returning `false`.
pub fn send_group(
    engine: &mut dyn Engine,
    group_name: &str,
    paths: &[String],
    progress: &mut dyn FnMut(usize) -> bool,
) -> Result<SendReport, ControlError> {
    let album = group_album(engine, group_name)?;
    let mut sent = SendReport::default();
    let (mut done, mut size) = (0, next_batch(0, Duration::ZERO));
    while done < paths.len() {
        if !progress(done) {
            sent.cancelled = true;
            break;
        }
        let batch = &paths[done..(done + size).min(paths.len())];
        let started = Instant::now();
        let report = engine.execute(
            "library.import",
            json!({"paths": batch, "mode": "add", "album": album}),
        )?;
        size = next_batch(batch.len(), started.elapsed());
        done += batch.len();
        sent.added += (ids(&report, "imported").len() + ids(&report, "restored").len()) as u64;
        sent.failed += count(&report, "failed");
        // A file LightCraft has under this path or with these bytes is not
        // imported again and does not join the album by itself.
        let mut existing = Vec::new();
        for duplicate in report
            .get("duplicates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            match duplicate.get("existing").and_then(Value::as_u64) {
                Some(id)
                    if duplicate.get("existingDeleted").and_then(Value::as_bool) != Some(true) =>
                {
                    existing.push(id);
                }
                _ => sent.failed += 1,
            }
        }
        if !existing.is_empty() {
            sent.already_there += existing.len() as u64;
            engine.execute("album.addPhotos", json!({"id": album, "ids": existing}))?;
        }
    }
    if !sent.cancelled {
        progress(done);
    }
    // Show the album; the photos are there even if this fails.
    if engine
        .execute("library.source", json!({"kind": "album", "id": album}))
        .is_err()
    {
        tracing::debug!("LightCraft did not show the album");
    }
    Ok(sent)
}

/// The path LightCraft is given for each image: its first copy that can be
/// named here. LightCraft finds a photo it has under another copy by its
/// bytes. Returns the paths and the number of images left out.
pub fn group_paths(group: &GroupHandoff) -> (Vec<String>, u64) {
    let mut paths = Vec::with_capacity(group.available.len());
    let mut unrepresentable = 0;
    for asset in &group.available {
        match asset.locations.iter().find_map(native_path) {
            Some(path) => paths.push(path),
            None => unrepresentable += 1,
        }
    }
    (paths, unrepresentable)
}

fn native_path(location: &HandoffLocation) -> Option<String> {
    let root = path_from_key(&location.source_root).ok()?;
    let path = root.join(NativePathCodec.decode(&location.relative_path).ok()?);
    path.to_str()?;
    Some(display_path(&path))
}

fn port_file(data_dir: &Path) -> PathBuf {
    data_dir.join(PORT_FILE)
}

fn remembered_port(data_dir: &Path) -> Option<u16> {
    fs::read_to_string(port_file(data_dir))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

/// Why a group could not be sent.
#[derive(Debug)]
pub enum OpenError {
    NotInstalled,
    /// LightCraft started but its control channel never answered.
    NoAnswer,
    /// LightCraft answered without a library open.
    NoLibrary,
    /// LightCraft has a library open other than Mochi's.
    OtherLibrary,
    Control(ControlError),
}

impl From<ControlError> for OpenError {
    fn from(error: ControlError) -> Self {
        Self::Control(error)
    }
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        Self::Control(ControlError::Io(error))
    }
}

/// The LightCraft Mochi started earlier, if it still answers, or a newly
/// started one on Mochi's own library. Also says whether it was started now.
fn connect_or_start(
    data_dir: &Path,
    library: &Path,
) -> Result<(ControlConnection, bool), OpenError> {
    // A remembered port that does not answer as LightCraft was taken by
    // something else; LightCraft is then started anew.
    if let Some(port) = remembered_port(data_dir)
        && let Ok(mut connection) = ControlConnection::connect(port)
        && open_library(&mut connection).is_ok()
    {
        check_library(&mut connection, library)?;
        return Ok((connection, false));
    }
    let program = find_lightcraft().ok_or(OpenError::NotInstalled)?;
    let port = free_port()?;
    start_lightcraft(&program, port, library)?;
    fs::create_dir_all(data_dir)?;
    fs::write(port_file(data_dir), port.to_string())?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Ok(mut connection) = ControlConnection::connect(port) {
            check_library(&mut connection, library)?;
            return Ok((connection, true));
        }
        if Instant::now() >= deadline {
            return Err(OpenError::NoAnswer);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn open_error_message(error: &OpenError) -> String {
    match error {
        OpenError::NotInstalled => "LightCraft is not installed.".to_owned(),
        OpenError::NoAnswer => "LightCraft did not start in time. Try again once it is open.".to_owned(),
        OpenError::NoLibrary => "LightCraft could not open Mochi's library. If LightCraft was already open on it, quit LightCraft and try again so Mochi can start it.".to_owned(),
        OpenError::OtherLibrary => "LightCraft is open on another library. Quit LightCraft and try again so Mochi can open its own LightCraft library.".to_owned(),
        OpenError::Control(ControlError::Refused(reason)) => {
            format!("LightCraft could not add the images: {reason}")
        }
        OpenError::Control(_) => "Mochi lost contact with LightCraft. Try again.".to_owned(),
    }
}

/// Stop the handoff in progress after LightCraft finishes its current
/// request. What was added stays.
#[tauri::command]
pub fn cancel_lightcraft_handoff() {
    CANCEL.store(true, Ordering::SeqCst);
}

/// Whether LightCraft is installed, so the group button can be offered.
#[tauri::command]
pub async fn get_lightcraft() -> CommandResult<LightcraftDto> {
    let installed = tauri::async_runtime::spawn_blocking(|| find_lightcraft().is_some())
        .await
        .unwrap_or(false);
    Ok(LightcraftDto { installed })
}

/// Add a group's originals to LightCraft in place, in an album named after
/// the group. Starts LightCraft when Mochi has not already.
#[tauri::command]
pub async fn open_group_in_lightcraft(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<OpenedInLightcraftDto> {
    let group_id = parse_id(&id)?;
    let group = read(&state, move |reader| reader.group_handoff(group_id))
        .await
        .map_err(|_| "This group no longer exists.".to_owned())?;
    send(app, &state, id, group, "this group's").await
}

/// Add images chosen in the library to LightCraft in place, in the
/// `Opened from Mochi` album. Progress events carry `request`, which the
/// interface chooses, in place of a group id.
#[tauri::command]
pub async fn open_assets_in_lightcraft(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<String>,
    request: String,
) -> CommandResult<OpenedInLightcraftDto> {
    let ids = asset_ids(&ids)?;
    let images = read(&state, move |reader| {
        reader.assets_handoff(&ids, CHOSEN_IMAGES_COLLECTION)
    })
    .await?;
    send(app, &state, request, images, "these").await
}

async fn send(
    app: AppHandle,
    state: &State<'_, AppState>,
    progress_id: String,
    group: GroupHandoff,
    whose: &str,
) -> CommandResult<OpenedInLightcraftDto> {
    let (paths, unrepresentable) = group_paths(&group);
    if paths.is_empty() {
        return Err(format!(
            "None of {whose} images are available. Connect their folders and try again."
        ));
    }
    let data_dir = state.storage.data_dir.clone();
    let name = group.name.clone();
    let started_at = Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _one_at_a_time = SENDING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        CANCEL.store(false, Ordering::SeqCst);
        let total = paths.len() as u64;
        let report = |done: usize| {
            let _ = app.emit(
                PROGRESS_EVENT,
                LightcraftProgressDto {
                    group_id: progress_id.clone(),
                    done: done as u64,
                    total,
                },
            );
        };
        report(0);
        let library = lightcraft_library_dir().ok_or(OpenError::NoLibrary)?;
        let (mut connection, started) = connect_or_start(&data_dir, &library)?;
        let sent = send_group(&mut connection, &name, &paths, &mut |done| {
            report(done);
            !CANCEL.load(Ordering::SeqCst)
        })?;
        Ok::<_, OpenError>((sent, started))
    })
    .await
    .map_err(|_| "the request was interrupted".to_owned())?;
    let (sent, started) = result.map_err(|error| {
        // LightCraft's reasons can name files, so only the kind is logged.
        let kind = match &error {
            OpenError::NotInstalled => "not installed".to_owned(),
            OpenError::NoAnswer => "no answer".to_owned(),
            OpenError::NoLibrary => "no library".to_owned(),
            OpenError::OtherLibrary => "other library".to_owned(),
            OpenError::Control(ControlError::Io(error)) => format!("{:?}", error.kind()),
            OpenError::Control(ControlError::Refused(_)) => "refused".to_owned(),
            OpenError::Control(ControlError::Malformed) => "malformed reply".to_owned(),
        };
        tracing::warn!(%kind, "images could not be sent to LightCraft");
        open_error_message(&error)
    })?;
    tracing::info!(
        added = sent.added,
        already_there = sent.already_there,
        failed = sent.failed,
        seconds = started_at.elapsed().as_secs_f64(),
        "sent images to LightCraft"
    );
    Ok(OpenedInLightcraftDto {
        added: sent.added,
        already_there: sent.already_there,
        failed: sent.failed,
        offline: group.offline,
        missing: group.missing,
        unrepresentable,
        lightcraft_started: started,
        cancelled: sent.cancelled,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use mochi_core::PathKey;
    use mochi_db::HandoffAsset;
    use mochi_platform::path_key;
    use uuid::Uuid;

    use super::*;

    /// An album: id, name, parent folder, whether it is a folder, photos.
    type FakeAlbum = (u64, String, Option<u64>, bool, Vec<u64>);

    /// A LightCraft library in memory: albums, photos by path, and every
    /// command it was sent.
    #[derive(Default)]
    struct FakeLightCraft {
        albums: Vec<FakeAlbum>,
        photos: HashMap<String, u64>,
        next_id: u64,
        calls: Vec<String>,
        failing: Vec<String>,
    }

    impl FakeLightCraft {
        fn id(&mut self) -> u64 {
            self.next_id += 1;
            self.next_id
        }

        fn album_json(&self, id: u64) -> Value {
            let (_, name, _, folder, photos) =
                self.albums.iter().find(|album| album.0 == id).unwrap();
            let children: Vec<Value> = self
                .albums
                .iter()
                .filter(|album| album.2 == Some(id))
                .map(|album| self.album_json(album.0))
                .collect();
            json!({"id": id, "name": name, "folder": folder, "count": photos.len(), "children": children})
        }

        fn album(&self, name: &str) -> &Vec<u64> {
            &self
                .albums
                .iter()
                .find(|album| album.1 == name && !album.3)
                .unwrap()
                .4
        }
    }

    impl Engine for FakeLightCraft {
        fn execute(&mut self, command: &str, params: Value) -> Result<Value, ControlError> {
            self.calls.push(command.to_owned());
            match command {
                "albums.list" => Ok(Value::Array(
                    self.albums
                        .iter()
                        .filter(|album| album.2.is_none())
                        .map(|album| self.album_json(album.0))
                        .collect(),
                )),
                "album.create" => {
                    let id = self.id();
                    self.albums.push((
                        id,
                        params["name"].as_str().unwrap().to_owned(),
                        params["parent"].as_u64(),
                        params["folder"].as_bool() == Some(true),
                        Vec::new(),
                    ));
                    Ok(json!({"id": id, "skipped": 0}))
                }
                "library.import" => {
                    assert_eq!(params["mode"], "add");
                    let album = params["album"].as_u64().unwrap();
                    let (mut imported, mut duplicates, mut failed) = (vec![], vec![], vec![]);
                    for path in params["paths"].as_array().unwrap() {
                        let path = path.as_str().unwrap().to_owned();
                        if self.failing.contains(&path) {
                            failed.push(json!([path, "unreadable"]));
                        } else if let Some(existing) = self.photos.get(&path) {
                            duplicates.push(
                                json!({"path": path, "existing": existing, "reason": "path"}),
                            );
                        } else {
                            let id = self.id();
                            self.photos.insert(path, id);
                            imported.push(id);
                        }
                    }
                    let entry = self
                        .albums
                        .iter_mut()
                        .find(|entry| entry.0 == album)
                        .unwrap();
                    entry.4.extend(&imported);
                    Ok(json!({"imported": imported, "duplicates": duplicates, "failed": failed}))
                }
                "album.addPhotos" => {
                    let album = params["id"].as_u64().unwrap();
                    let entry = self
                        .albums
                        .iter_mut()
                        .find(|entry| entry.0 == album)
                        .unwrap();
                    for id in params["ids"].as_array().unwrap() {
                        let id = id.as_u64().unwrap();
                        if !entry.4.contains(&id) {
                            entry.4.push(id);
                        }
                    }
                    Ok(json!({"added": 1, "skipped": 0}))
                }
                "library.source" => Ok(Value::Null),
                other => Err(ControlError::Refused(format!("unknown command `{other}`"))),
            }
        }
    }

    fn paths(count: usize) -> Vec<String> {
        (0..count)
            .map(|index| format!("/photos/{index}.arw"))
            .collect()
    }

    #[test]
    fn groups_go_into_an_album_in_the_mochi_folder_in_batches() {
        let mut lightcraft = FakeLightCraft::default();
        let sent = send_group(&mut lightcraft, "Iceland", &paths(60), &mut |_| true).unwrap();
        assert_eq!(
            sent,
            SendReport {
                added: 60,
                already_there: 0,
                failed: 0,
                cancelled: false
            }
        );
        let imports = lightcraft
            .calls
            .iter()
            .filter(|call| *call == "library.import")
            .count();
        assert_eq!(imports, 6, "2, 4, 8, 16, 16, then the last 14");
        assert_eq!(lightcraft.album("Iceland").len(), 60);
        let folder = lightcraft.albums.iter().find(|album| album.3).unwrap();
        assert_eq!(folder.1, "Mochi");
        assert_eq!(
            lightcraft
                .albums
                .iter()
                .find(|album| album.1 == "Iceland")
                .unwrap()
                .2,
            Some(folder.0)
        );
    }

    #[test]
    fn a_repeated_handoff_reuses_the_album_and_adds_nothing_twice() {
        let mut lightcraft = FakeLightCraft::default();
        send_group(&mut lightcraft, "Iceland", &paths(3), &mut |_| true).unwrap();
        let albums = lightcraft.albums.len();
        let photos = lightcraft.photos.len();
        let again = send_group(&mut lightcraft, "Iceland", &paths(4), &mut |_| true).unwrap();
        assert_eq!(
            again,
            SendReport {
                added: 1,
                already_there: 3,
                failed: 0,
                cancelled: false
            }
        );
        assert_eq!(lightcraft.albums.len(), albums, "same folder and album");
        assert_eq!(lightcraft.photos.len(), photos + 1);
        assert_eq!(lightcraft.album("Iceland").len(), 4);
    }

    #[test]
    fn photos_lightcraft_already_had_join_a_new_groups_album() {
        let mut lightcraft = FakeLightCraft::default();
        send_group(&mut lightcraft, "All", &paths(5), &mut |_| true).unwrap();
        let sent = send_group(&mut lightcraft, "Best", &paths(2), &mut |_| true).unwrap();
        assert_eq!(sent.already_there, 2);
        assert_eq!(lightcraft.album("Best").len(), 2);
        assert_eq!(lightcraft.album("All").len(), 5, "other albums untouched");
    }

    #[test]
    fn requests_are_sized_to_take_about_two_seconds() {
        let second = Duration::from_secs(1);
        assert_eq!(next_batch(0, Duration::ZERO), 2);
        // Cached files: grow, but at most double and never past the cap.
        assert_eq!(next_batch(2, Duration::from_millis(10)), 4);
        assert_eq!(next_batch(16, Duration::from_millis(10)), 16);
        // A slow USB drive: 1.6 s a file leaves one file per request.
        assert_eq!(next_batch(8, 13 * second), 1);
        assert_eq!(next_batch(4, 2 * second), 4);
        assert_eq!(next_batch(4, 4 * second), 2);
    }

    #[test]
    fn progress_is_reported_and_cancelling_keeps_what_was_added() {
        let mut lightcraft = FakeLightCraft::default();
        let mut seen = Vec::new();
        let sent = send_group(&mut lightcraft, "Iceland", &paths(10), &mut |done| {
            seen.push(done);
            done < 6
        })
        .unwrap();
        assert_eq!(seen, vec![0, 2, 6]);
        assert!(sent.cancelled);
        assert_eq!(sent.added, 6);
        assert_eq!(lightcraft.album("Iceland").len(), 6);

        let mut seen = Vec::new();
        let sent = send_group(&mut lightcraft, "Iceland", &paths(10), &mut |done| {
            seen.push(done);
            true
        })
        .unwrap();
        assert!(!sent.cancelled);
        assert_eq!(seen.last(), Some(&10));
        assert_eq!((sent.added, sent.already_there), (4, 6));
    }

    #[test]
    fn files_lightcraft_cannot_add_are_counted() {
        let mut lightcraft = FakeLightCraft {
            failing: vec!["/photos/1.arw".to_owned()],
            ..FakeLightCraft::default()
        };
        let sent = send_group(&mut lightcraft, "Iceland", &paths(3), &mut |_| true).unwrap();
        assert_eq!(sent.added, 2);
        assert_eq!(sent.failed, 1);
    }

    #[test]
    fn a_smart_album_or_folder_with_the_groups_name_is_not_used() {
        let mut lightcraft = FakeLightCraft::default();
        let folder = group_album(&mut lightcraft, "Placeholder").unwrap();
        let parent = lightcraft
            .albums
            .iter()
            .find(|album| album.0 == folder)
            .unwrap()
            .2;
        lightcraft
            .albums
            .push((99, "Iceland".to_owned(), parent, true, vec![]));
        let album = group_album(&mut lightcraft, "Iceland").unwrap();
        assert_ne!(album, 99);
    }

    #[test]
    fn only_mochis_own_lightcraft_library_is_used() {
        struct Info(Value);
        impl Engine for Info {
            fn execute(&mut self, _: &str, _: Value) -> Result<Value, ControlError> {
                Ok(self.0.clone())
            }
        }
        let library = Path::new("/libraries/Mochi");
        assert!(matches!(
            check_library(
                &mut Info(json!({"persistent": false, "photos": 0})),
                library
            ),
            Err(OpenError::NoLibrary)
        ));
        assert!(matches!(
            check_library(
                &mut Info(json!({"persistent": true, "path": "/libraries/Default"})),
                library
            ),
            Err(OpenError::OtherLibrary)
        ));
        assert!(
            check_library(
                &mut Info(json!({"persistent": true, "path": "/libraries/Mochi"})),
                library
            )
            .is_ok()
        );
    }

    #[test]
    fn the_control_connection_speaks_json_lines() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut requests = Vec::new();
            for reply in [
                // A stale reply to another id is skipped.
                vec![
                    json!({"id": 999, "ok": true, "result": 0}),
                    json!({"id": 1, "ok": true, "result": {"persistent": true, "path": "/lib"}}),
                ],
                vec![json!({"id": 2, "ok": false, "error": "unknown command `nope`"})],
                vec![json!({"ok": false, "error": "idle", "closed": "idle"})],
            ] {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                requests.push(serde_json::from_str::<Value>(&line).unwrap());
                for message in reply {
                    writeln!(writer, "{message}").unwrap();
                }
            }
            requests
        });
        let mut connection = ControlConnection::connect(port).unwrap();
        assert_eq!(
            open_library(&mut connection).unwrap(),
            Some(PathBuf::from("/lib"))
        );
        match connection.execute("nope", json!({})) {
            Err(ControlError::Refused(reason)) => assert!(reason.contains("nope")),
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert!(matches!(
            connection.execute("library.info", json!({})),
            Err(ControlError::Refused(_))
        ));
        let requests = server.join().unwrap();
        assert_eq!(
            requests[0],
            json!({"id": 1, "method": "engine.execute", "params": {"command": "library.info", "params": {}}})
        );
        assert_eq!(requests[1]["params"]["command"], "nope");
    }

    /// Against a real LightCraft started with `--control PORT` on a throwaway
    /// library: `MOCHI_LIGHTCRAFT_PORT=PORT MOCHI_LIGHTCRAFT_FILES=a.arw:b.arw
    /// cargo test -p mochi-app live_lightcraft -- --ignored`.
    #[test]
    #[ignore = "needs a running LightCraft"]
    fn live_lightcraft_adds_a_group_twice_without_duplicates() {
        let port: u16 = std::env::var("MOCHI_LIGHTCRAFT_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let files: Vec<String> =
            std::env::split_paths(&std::env::var_os("MOCHI_LIGHTCRAFT_FILES").unwrap())
                .map(|path| display_path(&path))
                .collect();
        let mut connection = ControlConnection::connect(port).unwrap();
        assert!(open_library(&mut connection).unwrap().is_some());
        let first = send_group(&mut connection, "Mochi smoke test", &files, &mut |_| true).unwrap();
        let again = send_group(&mut connection, "Mochi smoke test", &files, &mut |_| true).unwrap();
        assert_eq!(
            first.added + first.already_there + first.failed,
            files.len() as u64
        );
        assert_eq!(again.added, 0, "{again:?}");
        assert_eq!(again.already_there, first.added + first.already_there);
    }

    #[test]
    fn each_image_is_given_by_its_first_nameable_copy() {
        let root = tempfile::tempdir().unwrap();
        let location = |relative: &str| HandoffLocation {
            source_root: path_key(root.path()),
            relative_path: NativePathCodec.encode(Path::new(relative)),
        };
        let undecodable = HandoffLocation {
            source_root: PathKey::from_bytes(vec![0xff]),
            relative_path: NativePathCodec.encode(Path::new("x.arw")),
        };
        let group = GroupHandoff {
            name: "Iceland".to_owned(),
            available: vec![
                HandoffAsset {
                    asset_id: Uuid::new_v4(),
                    locations: vec![location("a/one.arw"), location("b/one.arw")],
                },
                HandoffAsset {
                    asset_id: Uuid::new_v4(),
                    locations: vec![undecodable.clone(), location("two.arw")],
                },
                HandoffAsset {
                    asset_id: Uuid::new_v4(),
                    locations: vec![undecodable],
                },
            ],
            offline: 0,
            missing: 0,
        };
        let (paths, unrepresentable) = group_paths(&group);
        assert_eq!(
            paths,
            vec![
                display_path(&root.path().join("a").join("one.arw")),
                display_path(&root.path().join("two.arw")),
            ]
        );
        assert_eq!(unrepresentable, 1);
    }
}
