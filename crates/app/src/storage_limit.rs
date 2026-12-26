//! Storage limit (Vibe Clip): once the clips here take more than the size
//! picked in Settings, the oldest that were never edited go to the Recycle
//! Bin, until the rest fit.
//!
//! What always stays: edited clips, clips in a collection, screenshots,
//! clips with a link or in the cloud, and anything that came in the last day
//! (just saved or imported). A clip brought back after the limit binned it
//! (with Undo, or from the Bin itself) stays from then on.
//!
//! Nothing is ever deleted for good, whatever "When you delete a clip" says:
//! where the Bin wouldn't keep a clip, the clip stays. It waits while you
//! play, record or stream, and the toast that says what went (with Undo)
//! waits until the window's looked at.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use egui_phosphor::regular as icon;

use crate::App;
use crate::clips::{self, Clip};
use crate::library::Binned;
use crate::store;
use crate::ui_kit;

/// The limits to pick from, in GB (Custom… takes any other).
pub const CHOICES: [u32; 5] = [10, 25, 50, 100, 250];
/// The least and most it can be, in GB.
pub const RANGE: std::ops::RangeInclusive<u32> = 1..=99_999;

const GB: u64 = 1024 * 1024 * 1024;
/// A clip this new always stays.
const NEW_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// How often it looks, and how long it waits after a clip couldn't go.
const EVERY: Duration = Duration::from_secs(30);
const AFTER_FAILURE: Duration = Duration::from_secs(10 * 60);
/// The most brought-back clips remembered (the newest).
const REMEMBERED: usize = 5000;

/// The limit's own state while the app runs.
#[derive(Default)]
pub struct State {
    next: Option<Instant>,
    /// The limit picked, while it's asked: some clips would go at once.
    ask: Option<Ask>,
    /// What went and hasn't been said yet: how many, their size, and how to
    /// put them back.
    unsaid: Option<(usize, u64, Binned)>,
}

struct Ask {
    gb: u32,
    clips: usize,
    bytes: u64,
    /// What the clips take now, and after.
    now: u64,
    after: u64,
}

impl State {
    pub fn asking(&self) -> bool {
        self.ask.is_some()
    }
}

/// What the clips on this computer take, with the originals kept for edits.
pub fn used(library: &[Clip]) -> u64 {
    library.iter().filter(|c| !c.cloud_only()).map(|c| c.size_bytes + c.kept_bytes).sum()
}

/// When a clip came to be here: the newest of its dates (an imported one
/// keeps when it was recorded, but its file is new).
fn came(c: &Clip) -> SystemTime {
    c.created.map_or(c.modified, |t| t.max(c.modified))
}

/// The clips to bin for the rest to take `limit` bytes or less: the oldest
/// never edited first, only as many as it takes, none that `keep` says stays.
fn to_bin<'a>(library: &'a [Clip], limit: u64, now: SystemTime, keep: impl Fn(&Clip) -> bool) -> Vec<&'a Clip> {
    let mut left = used(library);
    if left <= limit {
        return Vec::new();
    }
    let mut old: Vec<&Clip> = library.iter().filter(|c| c.unedited() && now.duration_since(came(c)).is_ok_and(|age| age >= NEW_FOR)).collect();
    old.sort_by_key(|c| c.captured_at());
    let mut go = Vec::new();
    for c in old {
        if left <= limit {
            break;
        }
        if keep(c) {
            continue;
        }
        left -= c.size_bytes;
        go.push(c);
    }
    go
}

/// The clips the limit has binned, by their path in the library: one that's
/// here again was brought back, so it stays.
fn binned_file(lib: &Path) -> PathBuf {
    lib.join(store::DIR).join("storage-limit.json")
}

fn in_library(lib: &Path, clip: &Path) -> String {
    clip.strip_prefix(lib).unwrap_or(clip).to_string_lossy().replace('\\', "/")
}

fn binned_before(lib: &Path) -> Vec<String> {
    std::fs::read(binned_file(lib)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Remember `clips` as binned by the limit. Before they go: a clip that
/// couldn't be remembered would be binned again each time it's brought back.
fn remember(lib: &Path, clips: &[PathBuf]) -> Result<(), String> {
    let mut all = binned_before(lib);
    for c in clips.iter().map(|c| in_library(lib, c)) {
        all.retain(|p| *p != c);
        all.push(c);
    }
    let from = all.len().saturating_sub(REMEMBERED);
    let path = binned_file(lib);
    std::fs::create_dir_all(lib.join(store::DIR)).map_err(|e| e.to_string())?;
    let part = path.with_extension("json.part");
    std::fs::write(&part, serde_json::to_vec(&all[from..]).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&part, &path).map_err(|e| e.to_string())
}

/// Forget `clips`, which stayed after all.
fn unremember(lib: &Path, clips: &[PathBuf]) {
    let stayed: HashSet<String> = clips.iter().map(|c| in_library(lib, c)).collect();
    let mut all = binned_before(lib);
    all.retain(|p| !stayed.contains(p));
    if let Ok(json) = serde_json::to_vec(&all) {
        let _ = std::fs::write(binned_file(lib), json);
    }
}

/// The largest file the Recycle Bin keeps for `lib`'s drive, in bytes. `None`:
/// it keeps none there (turned off, or a drive that has none, as USB and
/// network drives), and Windows deletes for good instead.
#[cfg(windows)]
fn bin_room(lib: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW};
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::{HSTRING, PCWSTR};
    const FIXED: u32 = 3;
    const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion";
    let dword = |root: HKEY, key: &str, name: &str| -> Option<u32> {
        let (mut value, mut size) = (0u32, 4u32);
        unsafe { RegGetValueW(root, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_DWORD, None, Some((&mut value as *mut u32).cast()), Some(&mut size)) }.is_ok().then_some(value)
    };
    let mut root = [0u16; 512];
    unsafe { GetVolumePathNameW(&HSTRING::from(lib.as_os_str()), &mut root) }.ok()?;
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != FIXED {
        return None;
    }
    let policy = format!(r"{EXPLORER}\Policies\Explorer");
    if [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].iter().any(|r| dword(*r, &policy, "NoRecycleFiles") == Some(1)) {
        return None;
    }
    let mut volume = [0u16; 64];
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume) }.ok()?;
    let volume = String::from_utf16_lossy(&volume);
    let guid = &volume[volume.find('{')?..=volume.find('}')?];
    let key = format!(r"{EXPLORER}\Explorer\BitBucket\Volume\{guid}");
    if dword(HKEY_CURRENT_USER, &key, "NukeOnDelete") == Some(1) {
        return None;
    }
    // Its size, in MB (nothing there yet: Windows' own, plenty for a clip).
    Some(dword(HKEY_CURRENT_USER, &key, "MaxCapacity").map_or(u64::MAX, |mb| u64::from(mb) * 1024 * 1024))
}

/// Elsewhere a file the Trash can't take is an error, and stays.
#[cfg(not(windows))]
fn bin_room(_: &Path) -> Option<u64> {
    Some(u64::MAX)
}

/// What became of the clips over the limit.
#[derive(Default)]
struct Went {
    moved: Vec<PathBuf>,
    bytes: u64,
    /// The rest: open somewhere, or an edit after all.
    stayed: usize,
    items: Vec<(PathBuf, Vec<store::Trashed>)>,
}

/// Move `go` to the Bin, remembering that they went.
fn bin(lib: &Path, library: &[Clip], go: &[Clip]) -> Result<Went, String> {
    let paths: Vec<PathBuf> = go.iter().map(|c| c.path.clone()).collect();
    remember(lib, &paths)?;
    let mut went = Went::default();
    for clip in go {
        // Its id once more, from the file itself.
        if store::read_id(&clip.path).is_some() {
            continue;
        }
        media::pcm::release(&clip.path);
        crate::proxy::release(&clip.path);
        match store::delete(clip, library, false) {
            Ok(items) => {
                went.items.push((clip.path.clone(), items));
                went.moved.push(clip.path.clone());
                went.bytes += clip.size_bytes;
            }
            Err(e) => eprintln!("storage limit: couldn't move {} to the {}: {e}", clip.path.display(), store::bin_name()),
        }
    }
    let stayed: Vec<PathBuf> = paths.into_iter().filter(|p| !went.moved.contains(p)).collect();
    went.stayed = stayed.len();
    if !stayed.is_empty() {
        unremember(lib, &stayed);
    }
    Ok(went)
}

fn count(n: usize) -> String {
    if n == 1 { "1 clip".to_owned() } else { format!("{n} clips") }
}

impl App {
    /// The clips a limit of `gb` would bin now.
    fn over_limit(&self, gb: u32) -> Vec<Clip> {
        let lib = &self.settings.output_dir;
        let limit = u64::from(gb) * GB;
        if used(&self.clips) <= limit {
            return Vec::new();
        }
        let Some(room) = bin_room(lib) else { return Vec::new() };
        let collected: HashSet<PathBuf> = self.collections.sets().into_values().flatten().collect();
        let back: HashSet<String> = binned_before(lib).into_iter().collect();
        // Without the edits folder the library didn't read clips' ids: a clip
        // whose original was deleted is still an edit.
        let read_ids = !lib.join(store::DIR).is_dir();
        let keep = |c: &Clip| {
            c.size_bytes >= room
                || collected.contains(&c.path)
                || self.links.get(&c.path).is_some()
                || self.in_cloud(&c.path)
                || self.busy_with(&c.path)
                || back.contains(&in_library(lib, &c.path))
                || read_ids && store::read_id(&c.path).is_some()
        };
        to_bin(&self.clips, limit, SystemTime::now(), keep).into_iter().cloned().collect()
    }

    /// Every so often, in the tray too: bin what's over the limit, and say
    /// what went once the window's looked at.
    pub(crate) fn pump_storage_limit(&mut self, ctx: &egui::Context) {
        if self.storage_limit.unsaid.is_some() && self.toast.is_none() && !self.in_tray && ctx.input(|i| i.viewport().focused == Some(true) && i.viewport().minimized != Some(true)) {
            let (n, bytes, binned) = self.storage_limit.unsaid.take().unwrap_or_default();
            let text = format!("Storage limit: moved {} ({}) to the {}", count(n), clips::human_bytes(bytes), store::bin_name());
            self.toast_action(icon::TRASH, text, "Undo", crate::shell::ToastAction::Undelete(binned));
        }
        let Some(gb) = self.settings.storage_limit_gb else { return };
        let now = Instant::now();
        let next = *self.storage_limit.next.get_or_insert(now + EVERY);
        // Never under a dialog, a selection or work on clips: what they're
        // about stays put. Nor while playing.
        let busy = self.playing()
            || self.transfer.is_some()
            || !self.renders.is_empty()
            || !self.selection.is_empty()
            || ui_kit::overlay_open(ctx)
            || ctx.input(|i| i.pointer.any_down());
        if now < next || busy {
            return;
        }
        let failed = self.bin_over_limit(gb);
        self.storage_limit.next = Some(Instant::now() + if failed { AFTER_FAILURE } else { EVERY });
    }

    /// Bin what's over the limit. Whether a clip couldn't go.
    fn bin_over_limit(&mut self, gb: u32) -> bool {
        let go = self.over_limit(gb);
        if go.is_empty() {
            return false;
        }
        let went = match bin(&self.settings.output_dir, &self.clips, &go) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("storage limit: couldn't write down what goes, so nothing does: {e}");
                return true;
            }
        };
        if !went.moved.is_empty() {
            let n = went.moved.len();
            eprintln!("storage limit: moved {} ({}) to the {}", count(n), clips::human_bytes(went.bytes), store::bin_name());
            let (all, bytes, binned) = self.storage_limit.unsaid.get_or_insert_default();
            *all += n;
            *bytes += went.bytes;
            for (clip, items) in went.items {
                let moments = crate::moments::of(&clip);
                binned.add(items, clip, moments);
            }
            crate::moments::forget(&went.moved);
            self.refresh_clips();
        }
        went.stayed > 0
    }

    /// Another limit picked in Settings: set, or asked first when clips
    /// would go at once.
    pub(crate) fn pick_storage_limit(&mut self, gb: Option<u32>) {
        let Some(gb) = gb else {
            self.settings.storage_limit_gb = None;
            return;
        };
        if bin_room(&self.settings.output_dir).is_none() {
            self.settings.storage_limit_gb = None;
            self.toast_error(format!("The {} is off for the drive your clips are on, so a storage limit can't be used", store::bin_name()));
            return;
        }
        let go = self.over_limit(gb);
        if go.is_empty() {
            self.settings.storage_limit_gb = Some(gb);
            self.storage_limit.next = None;
            return;
        }
        let bytes = go.iter().map(|c| c.size_bytes).sum();
        let now = used(&self.clips);
        self.storage_limit.ask = Some(Ask { gb, clips: go.len(), bytes, now, after: now - bytes });
    }

    /// "Keep your clips under 25 GB?", while it's asked.
    pub(crate) fn storage_limit_dialog(&mut self, ctx: &egui::Context) {
        let Some(ask) = &self.storage_limit.ask else { return };
        let (gb, n, bin) = (ask.gb, ask.clips, store::bin_name());
        let (mut yes, mut no) = (false, false);
        let modal = ui_kit::dialog(ctx, "storage_limit", 420.0, |ui| {
            ui_kit::dialog_title(ui, &format!("Keep your clips under {gb} GB?"));
            let which = if n == 1 { "The oldest one you never edited goes".to_owned() } else { format!("The {n} oldest you never edited go") };
            ui_kit::dialog_text(ui, &format!("Your clips take {}. {which} to the {bin} now ({}), and more do as new clips come in.", clips::human_bytes(ask.now), clips::human_bytes(ask.bytes)));
            ui_kit::dialog_text(ui, "Edited clips, clips in a collection, screenshots and clips from the last day always stay.");
            if ask.after > u64::from(gb) * GB {
                ui_kit::dialog_text(ui, &format!("Those take {}, so your clips stay over the limit.", clips::human_bytes(ask.after)));
            }
            ui_kit::hint(ui, &format!("The space comes back once the {bin} is emptied."));
            ui_kit::dialog_buttons(ui, |ui| {
                yes = ui.add(ui_kit::danger_button(format!("Move {} to {bin}", count(n)))).clicked();
                no = ui.add(ui_kit::button("Cancel", false).ghost()).clicked();
            });
        });
        if yes {
            self.storage_limit.ask = None;
            self.settings.storage_limit_gb = Some(gb);
            let failed = self.bin_over_limit(gb);
            self.storage_limit.next = Some(Instant::now() + if failed { AFTER_FAILURE } else { EVERY });
        } else if no || ui_kit::Dismissed::dismissed(&modal) {
            self.storage_limit.ask = None;
        }
    }

    /// Settings' Storage limit row.
    pub(crate) fn storage_limit_row(&mut self, l: &mut ui_kit::List) {
        let now = self.settings.storage_limit_gb;
        let used = used(&self.clips);
        let over = now.is_some_and(|gb| used > u64::from(gb) * GB);
        let note = match now {
            None => format!("Your clips take {}", clips::human_bytes(used)),
            Some(gb) if over => format!("{} of {gb} GB: the rest always stays, or goes when you're not playing", clips::human_bytes(used)),
            Some(gb) => format!("{} of {gb} GB", clips::human_bytes(used)),
        };
        let tip = format!("Past this, the oldest clips you never edited go to the {}. Edited clips, clips in a collection, screenshots and clips from the last day always stay, and so does one you bring back.", store::bin_name());
        let mut picked = None;
        l.row(ui_kit::Row::new("Storage limit").tip("Storage limit", &tip).note(note), |ui| {
            let mut choices = vec![ui_kit::Choice::new("Off")];
            choices.extend(CHOICES.iter().map(|gb| ui_kit::Choice::new(format!("{gb} GB"))));
            let at = match now {
                None => Some(0),
                Some(gb) => CHOICES.iter().position(|c| *c == gb).map(|i| i + 1),
            };
            let custom = Some(ui_kit::Custom { unit: "GB", range: RANGE, note: "any size" });
            picked = ui_kit::ChoiceField { id: "storage_limit", choices, custom, width: 140.0 }.show(ui, at, now.unwrap_or(CHOICES[2]));
        });
        match picked {
            Some(ui_kit::Chosen::Choice(0)) => self.pick_storage_limit(None),
            Some(ui_kit::Chosen::Choice(i)) => self.pick_storage_limit(Some(CHOICES[i - 1])),
            Some(ui_kit::Chosen::Number(gb)) => self.pick_storage_limit(Some(gb)),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + DAY * 20_000
    }

    /// A clip of `size` bytes saved `days` ago.
    fn clip(name: &str, size: u64, days: u32) -> Clip {
        let at = now() - DAY * days;
        Clip { path: PathBuf::from(name), name: name.into(), modified: at, created: Some(at), size_bytes: size, id: None, original: None, folder: None, kept_bytes: 0, cloud: None }
    }

    fn names(go: Vec<&Clip>) -> Vec<&str> {
        go.into_iter().map(|c| c.name.as_str()).collect()
    }

    #[test]
    fn the_oldest_go_and_only_as_many_as_it_takes() {
        let lib = [clip("new.mp4", 10, 2), clip("oldest.mp4", 10, 9), clip("middle.mp4", 10, 5)];
        assert!(names(to_bin(&lib, 30, now(), |_| false)).is_empty(), "at the limit, not over it");
        assert_eq!(names(to_bin(&lib, 29, now(), |_| false)), ["oldest.mp4"]);
        assert_eq!(names(to_bin(&lib, 15, now(), |_| false)), ["oldest.mp4", "middle.mp4"]);
    }

    #[test]
    fn what_always_stays() {
        let mut imported = clip("imported.mp4", 10, 90);
        imported.created = Some(now() - Duration::from_secs(60));
        let lib = [
            Clip { id: Some("abcdef12".into()), ..clip("edited.mp4", 10, 50) },
            Clip { kept_bytes: 40, original: Some("o.mp4".into()), ..clip("with original.mp4", 10, 50) },
            Clip { cloud: Some("x".into()), ..clip("cloud.mp4", 1000, 50) },
            clip("shot.png", 10, 50),
            clip("collected.mp4", 10, 50),
            clip("today.mp4", 10, 0),
            imported,
            clip("goes.mp4", 10, 3),
        ];
        assert_eq!(used(&lib), 110, "originals count, what's only in the cloud doesn't");
        assert_eq!(names(to_bin(&lib, 0, now(), |c| c.name == "collected.mp4")), ["goes.mp4"]);
    }

    /// A clip from the future (the clock was wrong) isn't old.
    #[test]
    fn a_wrong_clock_bins_nothing() {
        let mut c = clip("a.mp4", 10, 0);
        c.modified = now() + DAY * 30;
        assert!(to_bin(&[c], 0, now(), |_| false).is_empty());
    }

    #[test]
    fn remembers_what_it_binned() {
        let lib = std::env::temp_dir().join(format!("vc-limit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&lib);
        std::fs::create_dir_all(&lib).unwrap();
        let (a, b) = (lib.join("CS2").join("a.mp4"), lib.join("b.mp4"));
        remember(&lib, &[a.clone(), b.clone()]).unwrap();
        remember(&lib, std::slice::from_ref(&a)).unwrap();
        assert_eq!(binned_before(&lib), ["b.mp4", "CS2/a.mp4"], "each once");
        unremember(&lib, &[b]);
        assert_eq!(binned_before(&lib), ["CS2/a.mp4"]);
        std::fs::remove_dir_all(&lib).unwrap();
    }

    /// The whole way on real files: over the limit, the oldest goes to the
    /// Bin; brought back, it stays, and the next oldest goes instead. (Uses
    /// this computer's Bin: `cargo test storage_limit -- --ignored`.)
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn bins_the_oldest_and_leaves_what_comes_back() {
        use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
        let lib = std::env::temp_dir().canonicalize().unwrap();
        let lib = PathBuf::from(lib.to_string_lossy().trim_start_matches(r"\\?\")).join(format!("vc-limit-real-{}", std::process::id()));
        std::fs::create_dir_all(lib.join("CS2")).unwrap();
        std::fs::create_dir_all(lib.join(store::DIR)).unwrap();
        for (name, days) in [("CS2/a.mp4", 9), ("b.mp4", 5), ("c.mp4", 3), ("today.mp4", 0)] {
            let path = lib.join(name);
            std::fs::write(&path, vec![0u8; 1000]).unwrap();
            let at = SystemTime::now() - DAY * days;
            std::fs::File::options().write(true).open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(at).set_created(at)).unwrap();
        }
        let room = bin_room(&lib);
        eprintln!("the bin keeps files up to {:?} here", room.map(clips::human_bytes));
        assert!(room.is_some_and(|r| r > 1000), "this drive has a bin");
        let over = |limit| {
            let library = clips::scan(&lib);
            let back = binned_before(&lib);
            let go: Vec<Clip> = to_bin(&library, limit, SystemTime::now(), |c| back.contains(&in_library(&lib, &c.path))).into_iter().cloned().collect();
            (library, go)
        };
        let (library, go) = over(3000);
        let first = bin(&lib, &library, &go).unwrap();
        let gone = !lib.join("CS2/a.mp4").exists() && lib.join("b.mp4").exists();
        let restored = store::restore(&first.items.iter().flat_map(|(_, i)| i.clone()).collect::<Vec<_>>());
        let back = lib.join("CS2/a.mp4").exists();
        let next: Vec<String> = over(3000).1.iter().map(|c| c.name.clone()).collect();
        // One that's open can't go: it stays, and isn't taken for brought back.
        let (library, go) = over(3000);
        let locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(lib.join("b.mp4")).unwrap();
        let second = bin(&lib, &library, &go).map(|w| (w.moved.len(), w.stayed));
        drop(locked);
        let remembered = binned_before(&lib);
        // Nothing of the test left in the Bin, whatever happened.
        let ours: Vec<_> = trash::os_limited::list().unwrap().into_iter().filter(|i| i.original_path().starts_with(&lib)).collect();
        let left = ours.len();
        trash::os_limited::purge_all(ours).unwrap();
        std::fs::remove_dir_all(&lib).unwrap();
        assert_eq!((first.moved.len(), first.bytes, first.stayed), (1, 1000, 0));
        assert!(gone, "only the oldest went");
        assert!(restored.is_ok() && back, "{restored:?}");
        assert_eq!(next, ["b.mp4"], "what came back stays");
        assert_eq!(second, Ok((0, 1)), "one that's locked stays");
        assert_eq!(remembered, ["CS2/a.mp4"]);
        assert_eq!(left, 0);
    }
}
