//! Bundled CLI brand marks. Provenance and licenses live in assets/cli.
use super::theme::Palette;
use gpui::{AnyElement, Image, ImageFormat, IntoElement, Styled, img, px};
use gpui_component::Icon;
use gpui_kit_assets::IconName;
use std::{collections::HashMap, sync::{Arc, OnceLock}};

#[derive(rust_embed::RustEmbed)]
#[folder = "assets/cli"]
struct Brands;

type Images = HashMap<(String, bool), Arc<Image>>;
static IMAGES: OnceLock<Images> = OnceLock::new();

pub fn tool_icon(command: &str, size: f32, p: &Palette) -> AnyElement {
    let command = std::path::Path::new(command).file_name().and_then(|s| s.to_str()).unwrap_or(command);
    let brand = match command {
        "cursor-agent" => "cursor", "kiro-cli" => "kiro", "droid" => "factory",
        "agy" => "antigravity", other => other,
    };
    let images = IMAGES.get_or_init(|| {
        let mut images = HashMap::new();
        for name in Brands::iter() {
            let (brand, ext) = name.rsplit_once('.').unwrap_or_default();
            let format = match ext { "svg" => ImageFormat::Svg, "png" => ImageFormat::Png, _ => continue };
            let Some(asset) = Brands::get(&name) else { continue; };
            for dark in [false, true] {
                let bytes = if ext == "svg" {
                    let fg = if dark { "#ededed" } else { "#242429" };
                    let mut svg = String::from_utf8_lossy(&asset.data).replace("currentColor", fg);
                    if brand == "pi" {
                        // SVG rasterization has no system color-scheme media query.
                        if let (Some(start), Some(end)) = (svg.find("<style>"), svg.find("</style>")) {
                            svg.replace_range(start..end + "</style>".len(), "");
                        }
                        svg = svg.replace("class=\"mark\"", &format!("fill=\"{fg}\""));
                    } else if brand == "omp" {
                        svg = svg.replace("#fafafa", fg);
                    }
                    // Give em-sized SVGs a concrete intrinsic size for the rasterizer.
                    svg.replace("\"1em\"", "\"64\"").into_bytes()
                } else { asset.data.to_vec() };
                images.insert((brand.to_string(), dark), Arc::new(Image::from_bytes(format, bytes)));
            }
        }
        images
    });
    match images.get(&(brand.to_string(), p.dark)) {
        Some(image) => img(image.clone()).size(px(size)).flex_shrink_0().into_any_element(),
        None => Icon::new(IconName::Bot).size(px(size)).text_color(p.icon).into_any_element(),
    }
}
