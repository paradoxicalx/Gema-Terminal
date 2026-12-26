# Bundled fonts

Unmodified files under the SIL Open Font License 1.1 (`*-OFL.txt`), which must be shipped with the app.

| Font | Version | Source |
| --- | --- | --- |
| Open Sans Regular, Medium, SemiBold, Bold | 3.003 | Google Fonts, `fonts.gstatic.com/s/opensans/v44` (static files; the project's own repository has no Medium) |
| Noto Sans Mono Regular, Bold | 2.015 | `github.com/notofonts/notofonts.github.io`, `fonts/NotoSansMono/hinted/ttf` |

`src/fonts.rs` loads them and explains why each weight needs its own file.
