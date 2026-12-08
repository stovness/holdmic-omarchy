//! Tray pixmaps, rendered from the SVGs in `data/icons` by `build.rs`.

use ksni::Icon;

use crate::tray::TrayState;

/// Sizes embedded for the status notifier item.
pub const SIZES: [i32; 3] = [22, 32, 48];

fn data(state: &str, size: i32) -> &'static [u8] {
    macro_rules! blob {
        ($name:literal, $size:literal) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/tray-", $name, "-", $size, ".argb")) as &[u8]
        };
    }
    match (state, size) {
        ("live", 22) => blob!("live", "22"),
        ("live", 32) => blob!("live", "32"),
        ("live", 48) => blob!("live", "48"),
        ("muted", 22) => blob!("muted", "22"),
        ("muted", 32) => blob!("muted", "32"),
        ("muted", 48) => blob!("muted", "48"),
        ("off", 22) => blob!("off", "22"),
        ("off", 32) => blob!("off", "32"),
        _ => blob!("off", "48"),
    }
}

/// ARGB pixmaps for one tray state.
pub fn tray_pixmaps(state: TrayState) -> Vec<Icon> {
    let name = match state {
        TrayState::Live => "live",
        TrayState::Muted => "muted",
        TrayState::Off => "off",
    };
    SIZES
        .iter()
        .map(|size| Icon {
            width: *size,
            height: *size,
            data: data(name, *size).to_vec(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_has_three_square_pixmaps() {
        for state in [TrayState::Live, TrayState::Muted, TrayState::Off] {
            let pixmaps = tray_pixmaps(state);
            assert_eq!(pixmaps.len(), SIZES.len());
            for icon in pixmaps {
                assert_eq!(icon.width, icon.height);
                assert_eq!(
                    icon.data.len(),
                    (icon.width * icon.height * 4) as usize,
                    "{}x{} is not ARGB32",
                    icon.width,
                    icon.height
                );
            }
        }
    }

    #[test]
    fn pixmaps_are_not_empty() {
        for state in [TrayState::Live, TrayState::Muted, TrayState::Off] {
            for icon in tray_pixmaps(state) {
                let opaque = icon.data.iter().step_by(4).any(|alpha| *alpha > 0);
                assert!(opaque, "{}px {state:?} pixmap is fully transparent", icon.width);
            }
        }
    }

    #[test]
    fn live_pixmap_has_green() {
        let icon = &tray_pixmaps(TrayState::Live)[2];
        let green = icon.data.as_chunks::<4>().0.iter().any(|px| {
            // ARGB32: alpha, red, green, blue.
            let (alpha, red, green, blue) = (
                u16::from(px[0]),
                u16::from(px[1]),
                u16::from(px[2]),
                u16::from(px[3]),
            );
            alpha > 128 && green > red + 40 && green > blue + 20
        });
        assert!(green, "live icon should contain green");
    }

    #[test]
    fn states_use_different_pixmaps() {
        let live = tray_pixmaps(TrayState::Live);
        let muted = tray_pixmaps(TrayState::Muted);
        let off = tray_pixmaps(TrayState::Off);
        assert_ne!(live[0].data, muted[0].data);
        assert_ne!(muted[0].data, off[0].data);
    }
}
