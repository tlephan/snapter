//! Colors and text for what Snapter draws over the screens.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSFontWeightSemibold, NSForegroundColorAttributeName,
};
use objc2_foundation::{NSAttributedString, NSDictionary, NSString};

pub type Rgb = (u8, u8, u8);

// The same as on Windows (`windows/paint.rs`).
pub const ACCENT: Rgb = (0x8f, 0x74, 0xff);
pub const PANEL: Rgb = (0x20, 0x1c, 0x2b);
pub const PANEL_EDGE: Rgb = (0x5a, 0x52, 0x70);
pub const PANEL_TEXT: Rgb = (0xff, 0xff, 0xff);

/// The parts of a color, from 0 to 1.
pub fn parts((r, g, b): Rgb) -> [f64; 3] {
    [r, g, b].map(|value| f64::from(value) / 255.0)
}

pub fn color(rgb: Rgb) -> Retained<NSColor> {
    let [r, g, b] = parts(rgb);
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0)
}

/// One line of text of this size, in points. Its digits are all equally wide.
pub fn text(line: &str, size: f64, shade: Rgb) -> Retained<NSAttributedString> {
    let shade = color(shade);
    // SAFETY: names of attributes, which are always there, with values of the kind they need.
    unsafe {
        let font = NSFont::monospacedDigitSystemFontOfSize_weight(size, NSFontWeightSemibold);
        let values: [&AnyObject; 2] = [&font, &shade];
        let attributes = NSDictionary::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &values,
        );
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(line),
            Some(&attributes),
        )
    }
}
