//! Who this application is, for the shell: Alterion Open Project.
//!
//! The launcher binary reads this same file (`aop-launcher` includes it by
//! path), so the editor and its splash cannot disagree about the name, the
//! version or the colour.

use alterion_shell::identity::{AppIdentity, DocumentType, LauncherArt};
use alterion_shell::launcher::{ACCENT_BRIGHT, INK, colour};
use gpui::{Bounds, PathBuilder, Window, point, px, quad, size};

/// Open Project, as the shell knows it.
pub static IDENTITY: AppIdentity = AppIdentity {
    name: "Alterion Open Project",
    short: "Open Project",
    slug: "alterion-open-project",
    env_prefix: "AOP",
    url_scheme: "aop",
    registry_key: r"Software\Alterion\Open Project",
    gitlab_path: "alterion-software/alterion-open-project",
    // Asked by its path, as every release of Open Project so far has been
    // found: the project exists there, so the path is its address.
    gitlab_project_id: None,
    gitlab_by_path: true,
    github_mirror: Some("Alterion-Software/Alterion-Open-Project"),
    documents: &[
        DocumentType {
            ext: "aprj",
            label: "Alterion Project plan",
            mime: "application/x-alterion-project",
            opens: true,
            saves: true,
        },
        DocumentType { ext: "xml", label: "Microsoft Project XML", mime: "application/xml", opens: true, saves: true },
        DocumentType { ext: "mpp", label: "Microsoft Project plan", mime: "application/vnd.ms-project", opens: true, saves: true },
        DocumentType { ext: "mpx", label: "Microsoft Project exchange", mime: "application/x-project", opens: true, saves: false },
        DocumentType {
            ext: "xlsx",
            label: "Excel workbook",
            mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            opens: true,
            saves: true,
        },
        DocumentType { ext: "csv", label: "Comma separated values", mime: "text/csv", opens: true, saves: true },
    ],
    accent: ACCENT,
    launcher_art: LauncherArt { native: (320.0, 260.0), paint: paint_art },
    welcome: "Alterion Open Project is free, and every part of it stays free. Nothing is locked \
              behind a payment, nothing is limited or slowed down, and there is nothing to buy. \
              If it has been useful and you would like to help it keep being built, the ways to \
              do that are below.",
    version: env!("CARGO_PKG_VERSION"),
    changelog: include_str!("../../../CHANGELOG.md"),
};

/// The accent, the launcher's bar and the application's own.
const ACCENT: u32 = 0x81b5b5;

/// What a row of the art is.
#[derive(Clone, Copy)]
enum Mark {
    Summary,
    Bar,
    Critical,
    Milestone,
}

/// The same little plan the application draws as its start-up art: x, width
/// and kind per row.
const ART: [(f32, f32, Mark); 10] = [
    (10.0, 210.0, Mark::Summary),
    (26.0, 96.0, Mark::Bar),
    (56.0, 128.0, Mark::Bar),
    (128.0, 74.0, Mark::Critical),
    (150.0, 0.0, Mark::Milestone),
    (40.0, 176.0, Mark::Summary),
    (58.0, 88.0, Mark::Bar),
    (110.0, 132.0, Mark::Bar),
    (176.0, 66.0, Mark::Critical),
    (208.0, 0.0, Mark::Milestone),
];

/// The chart art, scaled to `scale` of its native 320 x 260.
pub fn paint_art(origin_x: f32, origin_y: f32, scale: f32, window: &mut Window) {
    for (i, (x, w, mark)) in ART.iter().enumerate() {
        let y = origin_y + (20.0 + i as f32 * 23.0) * scale;
        let x = origin_x + x * scale;
        let w = w * scale;
        // A faint row line behind each mark.
        window.paint_quad(gpui::fill(
            Bounds::new(point(px(origin_x), px(y + 5.0 * scale)), size(px(320.0 * scale), px(1.0))),
            colour(INK, 0.05),
        ));
        match mark {
            Mark::Milestone => {
                let r = 7.0 * scale;
                let mut d = PathBuilder::fill();
                d.move_to(point(px(x), px(y)));
                d.line_to(point(px(x + r), px(y + r)));
                d.line_to(point(px(x), px(y + 2.0 * r)));
                d.line_to(point(px(x - r), px(y + r)));
                d.close();
                if let Ok(path) = d.build() {
                    window.paint_path(path, colour(ACCENT_BRIGHT, 1.0));
                }
            }
            _ => {
                let (fill, height, radius) = match mark {
                    Mark::Summary => (0xcfe3e3, 5.0, 1.0),
                    Mark::Critical => (0x9d474d, 10.0, 2.0),
                    _ => (0x3f7d7d, 10.0, 2.0),
                };
                window.paint_quad(quad(
                    Bounds::new(point(px(x), px(y)), size(px(w), px(height * scale))),
                    px(radius),
                    colour(fill, 0.35 + 0.07 * i as f32),
                    0.0,
                    gpui::transparent_black(),
                    Default::default(),
                ));
            }
        }
    }
}
