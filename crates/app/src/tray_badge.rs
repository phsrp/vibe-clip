//! What the tray icon says about capture.
//!
//! - Idle: the glyph as it is.
//! - Clipping (the replay buffer is on): the tile green. Recording: red.
//!   Streaming: purple (the app's own colours: `theme.rs`). The V stays
//!   white. Windows and Linux show these as ready-made images, one per state
//!   and size trays use (`assets/tray/`, made by `scripts/icons.py`).
//! - macOS: idle, a template image, which macOS tints to suit the menu bar,
//!   as its own icons. Capturing, the glyph in the state's colour, redrawn by
//!   macOS when the bar changes (`tray.rs`).

#[cfg(any(target_os = "macos", test))]
use image::{Rgba, RgbaImage};

/// What the icon shows. What's on, the most important first: streaming wins
/// over recording, recording over clipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Clipping,
    Recording,
    Streaming,
}

impl Status {
    pub fn of(clipping: bool, recording: bool, streaming: bool) -> Self {
        if streaming {
            Self::Streaming
        } else if recording {
            Self::Recording
        } else if clipping {
            Self::Clipping
        } else {
            Self::Idle
        }
    }

    /// The tray's tooltip.
    pub fn tooltip(self) -> &'static str {
        match self {
            Self::Idle => "Vibe Clip: not capturing",
            Self::Clipping => "Vibe Clip: clipping (replay buffer on)",
            Self::Recording => "Vibe Clip: recording",
            Self::Streaming => "Vibe Clip: streaming",
        }
    }
}

/// The glyph's PNGs for `status`, at the sizes trays show (16, 20, 24, 28,
/// 32, 40, 48 and 64 px).
#[cfg(any(windows, target_os = "linux"))]
pub fn glyph_pngs(status: Status) -> [&'static [u8]; 8] {
    macro_rules! sizes {
        ($name:literal) => {
            [
                include_bytes!(concat!("../assets/tray/", $name, "-16.png")).as_slice(),
                include_bytes!(concat!("../assets/tray/", $name, "-20.png")),
                include_bytes!(concat!("../assets/tray/", $name, "-24.png")),
                include_bytes!(concat!("../assets/tray/", $name, "-28.png")),
                include_bytes!(concat!("../assets/tray/", $name, "-32.png")),
                include_bytes!(concat!("../assets/tray/", $name, "-40.png")),
                include_bytes!(concat!("../assets/tray/", $name, "-48.png")),
                include_bytes!(concat!("../assets/tray/", $name, "-64.png")),
            ]
        };
    }
    match status {
        Status::Idle => sizes!("glyph"),
        Status::Clipping => sizes!("clipping"),
        Status::Recording => sizes!("recording"),
        Status::Streaming => sizes!("streaming"),
    }
}

/// macOS, while capturing: the glyph in `status`'s colour. `glyph` is a
/// mask (its alpha counts). `dark_bar` picks the app's dark-look colours,
/// else its light-look ones, which keep their contrast on a light bar
/// (`theme.rs`).
#[cfg(any(target_os = "macos", test))]
pub fn mac_coloured(glyph: &RgbaImage, status: Status, dark_bar: bool) -> RgbaImage {
    let pal = if dark_bar { &crate::theme::DARK } else { &crate::theme::LIGHT };
    let c = match status {
        Status::Idle => return glyph.clone(),
        Status::Clipping => pal.live,
        Status::Recording => pal.rec,
        Status::Streaming => pal.stream,
    };
    let mut img = RgbaImage::new(glyph.width(), glyph.height());
    for (x, y, p) in img.enumerate_pixels_mut() {
        let a = glyph.get_pixel(x, y)[3];
        if a != 0 {
            *p = Rgba([c.r(), c.g(), c.b(), a]);
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_picks_the_most_important() {
        assert_eq!(Status::of(false, false, false), Status::Idle);
        assert_eq!(Status::of(true, false, false), Status::Clipping);
        assert_eq!(Status::of(true, true, false), Status::Recording);
        assert_eq!(Status::of(true, true, true), Status::Streaming);
        assert_eq!(Status::of(true, false, true), Status::Streaming);
    }

    /// Every state has its images at every size, the size they say, with the
    /// tile in the state's colour and the V still white.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn state_images_are_there() {
        let want = [(Status::Clipping, [0x3D, 0xD6, 0x8C]), (Status::Recording, [0xFF, 0x50, 0x50]), (Status::Streaming, [0xA9, 0x70, 0xFF])];
        for (status, rgb) in want {
            for (png, size) in glyph_pngs(status).iter().zip([16, 20, 24, 28, 32, 40, 48, 64]) {
                let img = image::load_from_memory(png).unwrap().to_rgba8();
                assert_eq!(img.dimensions(), (size, size), "{status:?}");
                let near = |p: &Rgba<u8>| p[3] == 255 && (0..3).all(|i| p[i].abs_diff(rgb[i]) <= 3);
                assert!(img.pixels().filter(|p| near(p)).count() > (size * size / 12) as usize, "{status:?} at {size}: too little {rgb:?}");
                assert!(img.pixels().any(|p| p[3] == 255 && p.0[..3] == [255, 255, 255]), "{status:?} at {size}: no white V");
            }
        }
    }

    /// macOS: the glyph in the state's colour, its shape kept.
    #[test]
    fn mac_states_are_coloured() {
        let glyph = image::load_from_memory(include_bytes!("../assets/tray-mac.png")).unwrap().to_rgba8();
        for dark in [false, true] {
            let pal = if dark { &crate::theme::DARK } else { &crate::theme::LIGHT };
            for (status, c) in [(Status::Clipping, pal.live), (Status::Recording, pal.rec), (Status::Streaming, pal.stream)] {
                let img = mac_coloured(&glyph, status, dark);
                let solid = img.pixels().filter(|p| p[3] == 255 && p.0[..3] == [c.r(), c.g(), c.b()]).count();
                assert!(solid > 100, "{status:?} dark {dark}: too little colour");
                assert!(img.pixels().zip(glyph.pixels()).all(|(a, b)| a[3] == b[3]), "{status:?}: shape changed");
            }
        }
    }
}
