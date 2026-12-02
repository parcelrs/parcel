//! Window palette: a soft gray window, a white content card,
//! quiet muted text and low-contrast hover states. Derived from the active gpui-component theme.
use gpui::{Hsla, hsla};
use gpui_component::theme::Theme;

#[derive(Clone)]
#[allow(dead_code)] // the palette is a full set of tokens; not every one is used by every theme yet
pub struct Palette {
    pub dark: bool,
    pub window: Hsla, pub card: Hsla, pub border: Hsla,
    pub text: Hsla, pub text_strong: Hsla, pub muted: Hsla, pub faint: Hsla,
    pub hover: Hsla, pub row_hover: Hsla, pub row_active: Hsla, pub row_solid: Hsla, pub row_solid_hover: Hsla, pub ship_text: Hsla, pub ship_fg: Hsla, pub ship_bg: Hsla, pub ship_line: Hsla, pub update_button: Hsla, pub update_button_hover: Hsla, pub icon: Hsla, pub card_border: Hsla, pub border_strong: Hsla, pub peek: Hsla, pub window_solid: Hsla, pub hover_strong: Hsla, pub control_hover: Hsla, pub control_press: Hsla, pub selected: Hsla, pub tab_active: Hsla,
    pub accent: Hsla, pub success: Hsla, pub warning: Hsla, pub danger: Hsla,
}

impl Palette {
    pub fn new(theme: &Theme) -> Self {
        let dark = theme.is_dark();
        if dark {
            Self { dark, window: hsla(240. / 360., 0.027, 0.145, 0.94), card: hsla(240. / 360., 0.03, 0.115, 1.), border: hsla(0., 0., 1., 0.08),
                text: hsla(0., 0., 0.93, 1.), text_strong: hsla(0., 0., 1., 1.), muted: hsla(0., 0., 0.62, 1.), faint: hsla(0., 0., 0.45, 1.),
                hover: hsla(0., 0., 1., 0.035), row_hover: hsla(0., 0., 1., 0.045), row_active: hsla(0., 0., 1., 0.065), row_solid: hsla(240. / 360., 0.03, 0.21, 1.), row_solid_hover: hsla(240. / 360., 0.03, 0.25, 1.), ship_text: hsla(35. / 360., 0.65, 0.62, 1.), ship_fg: hsla(38. / 360., 0.80, 0.85, 1.), ship_bg: hsla(33. / 360., 0.45, 0.30, 1.), ship_line: hsla(33. / 360., 0.45, 0.40, 1.), update_button: hsla(226. / 360., 0.38, 0.52, 1.), update_button_hover: hsla(226. / 360., 0.40, 0.47, 1.), icon: hsla(0., 0., 0.60, 1.), card_border: hsla(0., 0., 1., 0.07), border_strong: hsla(0., 0., 1., 0.18), peek: hsla(240. / 360., 0.03, 0.19, 1.), window_solid: hsla(240. / 360., 0.027, 0.145, 1.), hover_strong: hsla(0., 0., 1., 0.065), control_hover: hsla(0., 0., 1., 0.10), control_press: hsla(0., 0., 1., 0.16), selected: hsla(0., 0., 1., 0.06), tab_active: hsla(0., 0., 1., 0.07),
                accent: hsla(0.70, 0.65, 0.72, 1.), success: hsla(0.38, 0.5, 0.55, 1.), warning: hsla(0.10, 0.75, 0.60, 1.), danger: hsla(0.0, 0.70, 0.62, 1.) }
        } else {
            Self { dark, window: hsla(240. / 360., 0.06, 0.967, 0.96), card: hsla(0., 0., 1., 1.), border: hsla(240. / 360., 0.10, 0.10, 0.08),
                text: hsla(240. / 360., 0.10, 0.12, 1.), text_strong: hsla(240. / 360., 0.10, 0.04, 1.), muted: hsla(240. / 360., 0.05, 0.42, 1.), faint: hsla(240. / 360., 0.04, 0.58, 1.),
                hover: hsla(240. / 360., 0.10, 0.10, 0.028), row_hover: hsla(240. / 360., 0.12, 0.20, 0.045), row_active: hsla(240. / 360., 0.12, 0.20, 0.065), row_solid: hsla(240. / 360., 0.08, 0.905, 1.), row_solid_hover: hsla(240. / 360., 0.08, 0.86, 1.), ship_text: hsla(32. / 360., 0.70, 0.38, 1.), ship_fg: hsla(40. / 360., 0.85, 0.94, 1.), ship_bg: hsla(34. / 360., 0.42, 0.44, 1.), ship_line: hsla(33. / 360., 0.45, 0.33, 1.), update_button: hsla(226. / 360., 0.40, 0.64, 1.), update_button_hover: hsla(226. / 360., 0.42, 0.58, 1.), icon: hsla(240. / 360., 0.04, 0.50, 1.), card_border: hsla(240. / 360., 0.10, 0.10, 0.06), border_strong: hsla(240. / 360., 0.10, 0.10, 0.20), peek: hsla(240. / 360., 0.10, 0.975, 1.), window_solid: hsla(240. / 360., 0.06, 0.967, 1.), hover_strong: hsla(240. / 360., 0.10, 0.10, 0.058), control_hover: hsla(0., 0., 0., 0.10), control_press: hsla(0., 0., 0., 0.16), selected: hsla(240. / 360., 0.10, 0.10, 0.048), tab_active: hsla(240. / 360., 0.10, 0.10, 0.05),
                accent: hsla(0.70, 0.55, 0.55, 1.), success: hsla(0.38, 0.55, 0.38, 1.), warning: hsla(0.09, 0.80, 0.45, 1.), danger: hsla(0.0, 0.65, 0.50, 1.) }
        }
    }
}

pub fn hue_for(name: &str) -> f32 { (name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) % 360) as f32 }
