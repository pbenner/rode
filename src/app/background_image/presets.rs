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
        crate::images::decode_bytes(self.bytes, "background.jpg", budget, limit)
            .with_context(|| format!("Cannot decode included background {}", self.name))
    }
}

const CC0: &str = "https://creativecommons.org/publicdomain/zero/1.0/";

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
    },
];

pub(super) fn find(id: &str) -> Option<&'static Preset> {
    ALL.iter().find(|preset| preset.id == id)
}
