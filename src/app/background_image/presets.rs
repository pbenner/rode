//! Reviewed, offline artwork. Keep source/rights records in backgrounds-NOTICE;
//! image bytes use the same decoder, worker and memory budget as local pictures.
use super::*;

pub(super) struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub themes: &'static str,
    pub credit: &'static str,
    pub source: &'static str,
    pub license: &'static str,
    pub license_url: &'static str,
    pub bytes: &'static [u8],
    /// Artwork region in normalized texture coordinates, excluding scan margins.
    pub content_uv: egui::Rect,
}

impl Preset {
    pub fn decode(
        &self,
        budget: &Arc<crate::images::Budget>,
        limit: usize,
    ) -> Result<crate::images::Decoded> {
        ensure!(
            self.bytes.len() as u64 <= MAX_BYTES,
            "Background image exceeds 32 MiB"
        );
        crate::images::decode_bytes(self.bytes, self.id, budget, limit)
            .with_context(|| format!("Cannot decode included background {}", self.name))
    }
}

const CC0: &str = "https://creativecommons.org/publicdomain/zero/1.0/";
pub(super) const DEFAULT_ID: &str = "dystopian-megacity";
pub(super) const FULL_IMAGE: egui::Rect =
    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));

pub(super) static ALL: &[Preset] = &[
    Preset {
        id: "pine-trees",
        name: "Pine Trees",
        themes: "Samurai and Sumi-e",
        credit: "Hasegawa Tōhaku · Tokyo National Museum",
        source: "https://commons.wikimedia.org/wiki/File:Hasegawa_Tohaku_-_Pine_Trees_(Sh%C5%8Drin-zu_by%C5%8Dbu)_-_right_hand_screen.jpg",
        license: "Public domain",
        license_url: "https://creativecommons.org/publicdomain/mark/1.0/",
        bytes: include_bytes!("../../../assets/backgrounds/pine-trees.jpg"),
        content_uv: FULL_IMAGE,
    },
    Preset {
        id: "storm-below-fuji",
        name: "Storm below Mount Fuji",
        themes: "Samurai and Sumi-e",
        credit: "Katsushika Hokusai · The Met, Rogers Fund, 1914",
        source: "https://www.metmuseum.org/art/collection/search/36492",
        license: "CC0 / public domain",
        license_url: CC0,
        bytes: include_bytes!("../../../assets/backgrounds/storm-below-fuji.jpg"),
        // The museum scan includes a pale paper/mount border. Keep its original
        // bytes and use only the printed area in previews and every viewport.
        content_uv: egui::Rect::from_min_max(
            egui::pos2(48. / 1969., 48. / 1336.),
            egui::pos2(1884. / 1969., 1298. / 1336.),
        ),
    },
    Preset {
        id: "red-road",
        name: "Red Road",
        themes: "Knight Rider and Carbon",
        credit: "Nicholas Ruggeri · 2016",
        source: "https://commons.wikimedia.org/wiki/File:Time_lapse_red_car_light_(Unsplash).jpg",
        license: "CC0",
        license_url: CC0,
        bytes: include_bytes!("../../../assets/backgrounds/red-road.jpg"),
        content_uv: FULL_IMAGE,
    },
    Preset {
        id: "urban-light-trails",
        name: "Urban Light Trails",
        themes: "Knight Rider, Carbon and SynthWave ’84",
        credit: "Verne Ho · 2015",
        source: "https://commons.wikimedia.org/wiki/File:Urban_light_trails_(Unsplash).jpg",
        license: "CC0",
        license_url: CC0,
        bytes: include_bytes!("../../../assets/backgrounds/urban-light-trails.jpg"),
        content_uv: FULL_IMAGE,
    },
    Preset {
        id: "dystopian-megacity",
        name: "Nightfall Megacity",
        themes: "Monokai Vibrant, Monokai Pro (CE), Carbon and Hologram",
        credit: "RODE original · AI-generated artwork",
        source: "https://github.com/pbenner/rode/blob/main/assets/backgrounds/dystopian-megacity.png",
        license: "MIT",
        license_url: "https://github.com/pbenner/rode/blob/main/LICENSE",
        bytes: include_bytes!("../../../assets/backgrounds/dystopian-megacity.png"),
        content_uv: FULL_IMAGE,
    },
    Preset {
        id: "dystopian-ashlands",
        name: "Ashland Relay",
        themes: "Monokai Dimmed, Carbon and Knight Rider",
        credit: "RODE original · AI-generated artwork",
        source: "https://github.com/pbenner/rode/blob/main/assets/backgrounds/dystopian-ashlands.png",
        license: "MIT",
        license_url: "https://github.com/pbenner/rode/blob/main/LICENSE",
        bytes: include_bytes!("../../../assets/backgrounds/dystopian-ashlands.png"),
        content_uv: FULL_IMAGE,
    },
    Preset {
        id: "dystopian-blackwater",
        name: "Blackwater District",
        themes: "Monokai Classic, Carbon and Ice",
        credit: "RODE original · AI-generated artwork",
        source: "https://github.com/pbenner/rode/blob/main/assets/backgrounds/dystopian-blackwater.png",
        license: "MIT",
        license_url: "https://github.com/pbenner/rode/blob/main/LICENSE",
        bytes: include_bytes!("../../../assets/backgrounds/dystopian-blackwater.png"),
        content_uv: FULL_IMAGE,
    },
];

pub(super) fn find(id: &str) -> Option<&'static Preset> {
    ALL.iter().find(|preset| preset.id == id)
}
