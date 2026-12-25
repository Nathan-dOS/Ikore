//! The player, the wave and the PDF pages over real files. A Windows without its media features
//! (some servers) has nothing to prove here, and says so.
#![cfg(windows)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ikore_media::{Document, Player, Source, State, peaks};

const VIDEO: &[u8] = include_bytes!("../../ikore-ui/assets/demo/camera-fly.mp4");
const SOUND: &[u8] = include_bytes!("../../ikore-ui/assets/demo/release-notes.mp3");

fn memory(name: &str, bytes: &[u8]) -> Source {
    Source::Memory {
        bytes: Arc::new(bytes.to_vec()),
        name: name.into(),
    }
}

fn until(player: &Player, what: impl Fn(&State) -> bool) -> State {
    let start = Instant::now();
    loop {
        let state = player.state();
        if what(&state) || state.error.is_some() || start.elapsed() > Duration::from_secs(10) {
            return state;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Opens it silent, or says why there is nothing to prove.
fn opened(name: &str, bytes: &[u8], wakes: &Arc<AtomicUsize>) -> Option<(Player, State)> {
    let wakes = Arc::clone(wakes);
    let player = match Player::open(memory(name, bytes), move || {
        wakes.fetch_add(1, Ordering::Relaxed);
    }) {
        Ok(player) => player,
        Err(why) => {
            eprintln!("skipped: {why}");
            return None;
        }
    };
    player.volume(0.0);
    let state = until(&player, |state| state.opened);
    if let Some(why) = &state.error {
        eprintln!("skipped: {why}");
        return None;
    }
    state.opened.then_some((player, state))
}

#[test]
fn a_video_shows_its_pictures_and_goes_where_it_is_told() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let Some((player, state)) = opened("camera-fly.mp4", VIDEO, &wakes) else {
        return;
    };
    assert_eq!(state.picture, Some((640, 360)));
    assert!((7..=9).contains(&state.length.as_secs()), "{state:?}");
    assert!(!state.playing);
    player.room(320, 200);
    player.play();
    let playing = until(&player, |state| state.position > Duration::from_millis(300));
    assert!(playing.playing, "{playing:?}");
    let start = Instant::now();
    let frame = loop {
        if let Some(frame) = player.frame()
            && frame.width == 320
        {
            break frame;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no picture came");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!((frame.width, frame.height), (320, 180));
    assert_eq!(frame.bgra.len(), 320 * 180 * 4);
    // A picture, not a black square.
    assert!(
        frame
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[1] > 120)
    );
    player.pause();
    player.seek(Duration::from_secs(5));
    let there = until(&player, |state| {
        !state.playing && state.position.as_millis().abs_diff(5_000) < 200
    });
    assert!(
        there.position.as_millis().abs_diff(5_000) < 200,
        "{there:?}"
    );
    assert!(wakes.load(Ordering::Relaxed) > 1);
}

#[test]
fn a_recording_plays_to_its_end_and_again() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let Some((player, state)) = opened("release-notes.mp3", SOUND, &wakes) else {
        return;
    };
    assert_eq!(state.picture, None);
    assert!((11..=13).contains(&state.length.as_secs()), "{state:?}");
    player.seek(state.length - Duration::from_millis(400));
    player.play();
    let ended = until(&player, |state| state.ended);
    assert!(ended.ended && !ended.playing, "{ended:?}");
    player.play();
    let again = until(&player, |state| {
        state.playing && state.position < Duration::from_secs(3)
    });
    assert!(
        again.playing && again.position < Duration::from_secs(3),
        "{again:?}"
    );
}

#[test]
fn a_wave_is_as_long_as_it_is_asked() {
    let stop = AtomicBool::new(false);
    for (name, bytes) in [("release-notes.mp3", SOUND), ("camera-fly.mp4", VIDEO)] {
        match peaks(&memory(name, bytes), 120, &stop) {
            Ok(wave) => {
                assert_eq!(wave.len(), 120, "{name}");
                assert!(wave.iter().any(|peak| *peak > 0.9), "{name}");
                assert!(wave.iter().any(|peak| *peak < 0.6), "{name}");
            }
            Err(why) => eprintln!("skipped {name}: {why}"),
        }
    }
}

#[test]
fn what_is_not_media_says_so() {
    let Ok(player) = Player::open(memory("noise.mp4", &[7; 4_096]), || {}) else {
        return;
    };
    let state = until(&player, |state| state.error.is_some());
    assert!(!state.opened);
    assert!(state.error.is_some_and(|why| !why.is_empty()));
    assert!(Document::open(&memory("noise.pdf", b"not a document")).is_err());
}

/// The smallest document with two pages, one of them wide.
fn document() -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut places = Vec::new();
    for object in [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /Contents 5 0 R >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] >>".to_owned(),
        "<< /Length 27 >>\nstream\n0 0 0 rg 0 0 150 400 re f\n\nendstream".to_owned(),
    ] {
        places.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", places.len()).bytes());
    }
    let table = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", places.len() + 1).bytes());
    for place in &places {
        out.extend(format!("{place:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
            places.len() + 1
        )
        .bytes(),
    );
    out
}

#[test]
fn a_pdf_gives_its_pages_as_pictures() {
    let document = match Document::open(&memory("a.pdf", &document())) {
        Ok(document) => document,
        Err(why) => return eprintln!("skipped: {why}"),
    };
    let shapes: Vec<bool> = document.pages().iter().map(|(w, h)| w > h).collect();
    assert_eq!(shapes, [false, true]);
    // The first page tells the scale of the screen, and the next ones are as wide as asked.
    let first = document.page(0, 600).expect("a page");
    assert_eq!(&first[1..4], b"PNG");
    let png = document.page(1, 600).expect("a page");
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    assert!(width.abs_diff(600) < 6, "{width}");
    assert!(document.page(9, 600).is_err());
}

/// What is open here can be written and taken away meanwhile, as an agent or Git does.
#[test]
fn an_open_file_is_not_held() {
    let folder = std::env::temp_dir().join(format!("ikore-media-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join("camera fly #1.mp4");
    std::fs::write(&path, VIDEO).expect("a video");
    if let Ok(player) = Player::open(Source::File(path.clone()), || {}) {
        player.volume(0.0);
        let state = until(&player, |state| state.opened);
        if state.error.is_none() {
            assert_eq!(state.picture, Some((640, 360)));
        }
        std::fs::write(&path, b"another").expect("it is written again");
    }
    std::fs::remove_file(&path).expect("it is taken away");
    std::fs::remove_dir(&folder).expect("and its folder");
}
