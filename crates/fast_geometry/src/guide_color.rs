//! The color of guides (the line tool's line, constraints): purple, unless the player's UI style is
//! about that color itself, which then marks what the mouse is on.

/// Linear red, green, blue.
pub const PURPLE: [f32; 3] = [0.6, 0.1, 1.0];
/// Where the style's accent is purple.
pub const BLUE: [f32; 3] = [0.05, 0.4, 1.0];
/// Accents less than this from purple's hue (degrees) are too close to it.
const CLOSE: f32 = 35.0;
/// Accents less colorful than this are told apart by that.
const GREY: f32 = 0.25;

/// The guides' color with a style's `accent`.
pub fn guide_color(accent: [f32; 3]) -> [f32; 3] {
    let close = hue(accent).zip(hue(PURPLE)).is_some_and(|(a, b)| {
        let apart = (a - b).rem_euclid(360.0);
        apart.min(360.0 - apart) < CLOSE
    });
    if close { BLUE } else { PURPLE }
}

/// The hue of a color, in degrees; `None` for greys.
fn hue([red, green, blue]: [f32; 3]) -> Option<f32> {
    let most = red.max(green).max(blue);
    let range = most - red.min(green).min(blue);
    if most <= 0.0 || range / most < GREY {
        return None;
    }
    let sixth = if most == red {
        (green - blue) / range
    } else if most == green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    Some((sixth * 60.0).rem_euclid(360.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purple_unless_the_accent_is() {
        // The default style's orange, a green, a grey, a blue.
        for accent in [
            [0.791, 0.258, 0.03],
            [0.05, 0.6, 0.1],
            [0.8, 0.8, 0.8],
            [0.05, 0.3, 0.9],
        ] {
            assert_eq!(guide_color(accent), PURPLE, "{accent:?}");
        }
        for accent in [[0.6, 0.1, 1.0], [0.4, 0.05, 0.6], [0.7, 0.1, 0.9]] {
            assert_eq!(guide_color(accent), BLUE, "{accent:?}");
        }
    }
}
