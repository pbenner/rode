# Supplemental upstream license texts

Some Cargo archives omit their upstream license files. These unchanged snapshots fill those gaps in the Debian package's third-party notices without requiring network access during collection. They retain their upstream licenses, independently of RODE's MIT license.

The BetterOffice 0.5.1 snapshots include its complete Apache-2.0 license and
NOTICE at the revision recorded in those crate archives. Its `yrs` dependency
has a separate pinned MIT notice. RODE's PowerPoint viewer does not bundle the
upstream JavaScript UI or its separate font packages.

The rdocx/oxml snapshots cover the Word engine at the revision recorded by its
crate archives. The notice collector also includes the licenses, attribution
notices and subset descriptions beside `oxml-layout`'s embedded fonts.

The `selectors` archive and its upstream tree omit the full MPL-2.0 text.
Its snapshot therefore uses Mozilla's official versioned license text, with
its contents pinned by SHA-256; source copyright headers are collected too.

The `ssfmt` archive declares `MIT OR Apache-2.0` but omits both full texts.
Its snapshot supplies Apache's official versioned Apache-2.0 text for that
licensing option, with the crate revision and content checksum recorded below.

`manifest.json` records the applicable package/version pairs, immutable upstream source URLs and SHA-256 hashes. Upstream commits match the `.cargo_vcs_info.json` shipped in those crate versions, with an explicitly recorded exception for SWC: its crate-recorded revisions returned HTTP 404 during review. Those entries retain the original revisions and use the upstream commit that last changed the complete Apache-2.0 `LICENSE`, including SWC's attribution. The builder verifies every used snapshot and collects the crate's own notices too, including egui's separate font licenses and REUSE license directories/copyright headers.

When updating dependencies, review the license files at the new crate's upstream revision, update the applicable manifest entries and snapshots, then build a package and run `python3 scripts/test-deb.py <package.deb>`. Do not substitute a generic SPDX identifier for an upstream copyright/permission notice. Snapshots are build inputs; their complete contents and source URLs appear in `THIRD-PARTY-NOTICES.gz`.

`synthwave84-LICENSE-MIT` is the complete MIT notice for Robb Owen’s SynthWave
’84 theme at revision `ecfa2fe1279f7233663fa3f98a96e6756000567b`. It is an
embedded artwork/data notice, rather than a Cargo dependency supplement:
`rode --theme-licenses` includes it, and the existing package collector retains
that complete output. Source and adaptation details live in
[`themes/syntax/README.md`](../../themes/syntax/README.md).

`monokai-pro-ce-LICENSE-MIT` is the unchanged MIT notice from the official
Monokai Pro community edition for Zed at revision
`7b4ebf709abe9870a3fc9bafc1e80796e5f0e97c`. The embedded interface and syntax
palettes adapt `themes/monokai-pro-ce.json` from that repository. The
`rode --theme-licenses` output includes this notice, so the existing package
collector retains it without a separate Cargo manifest entry. See
[`docs/themes.md`](../../docs/themes.md) for source and adaptation details.

`monokai-classic-LICENSE-MIT`, `one-monokai-LICENSE-MIT`, `monokai-vibrant-LICENSE-MIT` and
`monokai-dimmed-LICENSE-MIT` retain the complete notices for the additional
Monokai variants. Their pinned source revisions and transformations are recorded
in [`docs/licensing.md`](../../docs/licensing.md#additional-monokai-variants).
They are embedded data notices, included through `rode --theme-licenses` and
the existing package collector, rather than Cargo dependency supplements.
