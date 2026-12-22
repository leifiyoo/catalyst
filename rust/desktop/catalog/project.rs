use crate::desktop::tray::TrayExt;

mod media;

use gpui_kit::{
    base::SelectableText,
    component::{
        Disableable, IconName,
        button::{Button, ButtonVariants},
        text::TextView,
    },
    prelude::FluentBuilder as _,
    *,
};
use pulldown_cmark::{Event, Options, Parser};
use reqwest::Url;
use serde_json::Value;

use super::{Catalog, date, rows, text};
use crate::desktop::design::{Metrics, Palette, TypeRole, column, error, row, typography};
use media::{image_source, loaded_size, safe_https};

const IMAGE_RADIUS: f32 = 8.;

#[derive(Clone)]
pub(super) struct Project {
    pub id: String,
    pub title: String,
    pub slug: Option<String>,
    pub icon: Option<String>,
    pub description: String,
}

impl Project {
    pub(super) fn new(value: &Value) -> Self {
        let title = text(value, "title");
        Self {
            id: text(value, "projectId").to_owned(),
            title: if title.trim().is_empty() {
                "Untitled Project".to_owned()
            } else {
                title.to_owned()
            },
            slug: value["slug"].as_str().map(str::to_owned),
            icon: safe_https(text(value, "iconUrl")).map(Into::into),
            description: text(value, "description").to_owned(),
        }
    }
}

#[derive(Clone)]
struct GalleryImage {
    url: Url,
    title: SharedString,
    description: SharedString,
}

pub(super) struct Details {
    project: Project,
    info: Value,
    readme: SharedString,
    gallery: Vec<GalleryImage>,
}

impl Details {
    pub(super) fn new(info: Value) -> Self {
        let mut gallery: Vec<_> = rows(&info["gallery"])
            .iter()
            .filter_map(|value| {
                let url = safe_https(text(value, "url"))?;
                let name = text(value, "title");
                Some((
                    value["featured"].as_bool().unwrap_or_default(),
                    GalleryImage {
                        url,
                        title: if name.is_empty() {
                            "Gallery Image".into()
                        } else {
                            name.to_owned().into()
                        },
                        description: text(value, "description").to_owned().into(),
                    },
                ))
            })
            .collect();
        gallery.sort_by_key(|(featured, _)| !featured);
        let gallery = gallery.into_iter().map(|(_, image)| image).collect();
        let body = text(&info, "body");
        let readme = sanitize_readme(if body.trim().is_empty() {
            text(&info, "description")
        } else {
            body
        });
        Self {
            project: Project::new(&info),
            info,
            readme: readme.into(),
            gallery,
        }
    }
}

impl Catalog {
    pub(super) fn loaded_project<'a>(&'a self, project: &'a Project) -> &'a Project {
        self.projects
            .get(&project.id)
            .and_then(Option::as_ref)
            .and_then(|result| result.as_ref().ok())
            .map_or(project, |details| &details.project)
    }

    pub(super) fn details_view(&self, project: &Project, cx: &Context<Self>) -> Div {
        let p = Palette::of(cx);
        let details = self.projects.get(&project.id).and_then(Option::as_ref);
        let info = details
            .and_then(|result| result.as_ref().ok())
            .map(|details| &details.info);
        let hit = self.search.as_ref().and_then(|(_, data)| {
            rows(&data["hits"])
                .iter()
                .find(|hit| text(hit, "projectId") == project.id.as_str())
        });
        let loaded = self.loaded_project(project);
        let description = if loaded.description.is_empty() {
            &project.description
        } else {
            &loaded.description
        };
        let project = loaded;
        let author = info
            .map(|v| text(v, "author"))
            .filter(|author| !author.is_empty())
            .or_else(|| hit.map(|v| text(v, "author")))
            .unwrap_or_default();
        let modified = info
            .map(|v| text(v, "dateModified"))
            .filter(|date| !date.is_empty())
            .or_else(|| hit.map(|v| text(v, "dateModified")))
            .unwrap_or_default();
        let installed_file = self
            .entries()
            .iter()
            .find(|entry| text(entry, "projectId") == project.id.as_str())
            .map(|entry| text(entry, "fileName"))
            .filter(|file| !file.is_empty());
        let mut links = row().gap_1().flex_wrap();
        if let Some(site) = info
            .and_then(|v| safe_https(text(v, "projectUrl")))
            .or_else(|| {
                let mut url = safe_https("https://modrinth.com")?;
                url.path_segments_mut().ok()?.extend([
                    self.server.as_ref()?.kind,
                    project.slug.as_deref().unwrap_or(&project.id),
                ]);
                Some(url)
            })
        {
            links = links.child(link_button(
                "modrinth-project-link",
                "View on Modrinth",
                site,
            ));
        }
        if let Some(info) = info {
            for (key, label) in [
                ("sourceUrl", "Source Code"),
                ("issuesUrl", "Issue Tracker"),
                ("wikiUrl", "Wiki"),
            ] {
                if let Some(url) = safe_https(text(info, key)) {
                    links = links.child(link_button(key, label, url));
                }
            }
        }
        let action = self.project_action(project, true, cx);
        let chips = info.or(hit).map(|value| {
            metadata(
                value,
                if info.is_some() {
                    "followers"
                } else {
                    "follows"
                },
                cx,
            )
        });
        let mut body = column().gap(px(20.)).child(
            column()
                .gap(px(18.))
                .p(px(22.))
                .rounded(px(20.))
                .bg(p.panel)
                .child(
                    row()
                        .gap(px(Metrics::GRID_GUTTER))
                        .child(avatar(project, 64., cx))
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(typography(TypeRole::PageTitle).child(project.title.clone()))
                                .child(typography(TypeRole::Subhead).text_color(p.muted).child(
                                    match (author.is_empty(), modified.is_empty()) {
                                        (false, false) => {
                                            format!("by {author} · updated {}", date(modified))
                                        }
                                        (false, true) => format!("by {author}"),
                                        (true, false) => format!("Updated {}", date(modified)),
                                        _ => String::new(),
                                    },
                                )),
                        )
                        .child(action),
                )
                .when(!description.is_empty(), |el| {
                    el.child(typography(TypeRole::Body).child(description.to_owned()))
                })
                .children(chips)
                .child(
                    row()
                        .justify_between()
                        .gap_3()
                        .flex_wrap()
                        .child(links)
                        .when_some(installed_file, |el, file| {
                            el.child(typography(TypeRole::Footnote).text_color(p.muted).child(
                                SelectableText::new(
                                    "modrinth-project-installed-file",
                                    file.to_owned(),
                                ),
                            ))
                        }),
                ),
        );
        match details {
            None => body.child(
                typography(TypeRole::Subhead)
                    .text_color(p.muted)
                    .child("Loading…"),
            ),
            Some(Err(message)) => {
                let id = project.id.clone();
                body.child(error(format!("Couldn't load details: {message}"), cx))
                    .child(
                        Button::new("retry-modrinth-detail")
                            .label("Retry")
                            .ghost()
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.load_details(id.clone(), window, cx)
                            })),
                    )
            }
            Some(Ok(details)) => {
                if let Some(image) = details.gallery.get(self.gallery) {
                    let count = details.gallery.len();
                    let fullscreen = image.clone();
                    let clicked = image.clone();
                    body = body.child(
                        column()
                            .gap_2()
                            .child(
                                div()
                                    .id("modrinth-preview")
                                    .cursor_pointer()
                                    .child(preview(image, px(240.), p))
                                    .on_click(move |_, window, cx| {
                                        show_image(clicked.clone(), window, cx)
                                    }),
                            )
                            .child(
                                row()
                                    .justify_between()
                                    .gap_2()
                                    .flex_wrap()
                                    .child(
                                        column()
                                            .gap_1()
                                            .child(
                                                typography(TypeRole::RowTitle)
                                                    .child(image.title.clone()),
                                            )
                                            .when(!image.description.is_empty(), |el| {
                                                el.child(
                                                    typography(TypeRole::Subhead)
                                                        .text_color(p.muted)
                                                        .child(image.description.clone()),
                                                )
                                            }),
                                    )
                                    .child(
                                        row()
                                            .gap_2()
                                            .flex_wrap()
                                            .when(count > 1, |el| {
                                                el.child(
                                                    Button::new("previous-modrinth-image")
                                                        .icon(IconName::ChevronLeft)
                                                        .tooltip("Previous image")
                                                        .ghost()
                                                        .rounded_full()
                                                        .disabled(self.gallery == 0)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.gallery =
                                                                this.gallery.saturating_sub(1);
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(div().text_color(p.muted).child(format!(
                                                    "{} of {count}",
                                                    self.gallery + 1
                                                )))
                                                .child(
                                                    Button::new("next-modrinth-image")
                                                        .icon(IconName::ChevronRight)
                                                        .tooltip("Next image")
                                                        .ghost()
                                                        .rounded_full()
                                                        .disabled(self.gallery + 1 == count)
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.gallery = (this.gallery + 1)
                                                                    .min(count - 1);
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("enlarge-modrinth-image")
                                                    .icon(IconName::Maximize)
                                                    .tooltip("Enlarge")
                                                    .ghost()
                                                    .rounded_full()
                                                    .on_click(move |_, window, cx| {
                                                        show_image(fullscreen.clone(), window, cx)
                                                    }),
                                            ),
                                    ),
                            ),
                    );
                }
                body.child(
                    column()
                        .gap_2()
                        .p(px(22.))
                        .rounded(px(20.))
                        .bg(p.panel)
                        .when(details.readme.trim().is_empty(), |el| {
                            el.child(
                                typography(TypeRole::Subhead)
                                    .text_color(p.muted)
                                    .child("No readme provided."),
                            )
                        })
                        .when(!details.readme.trim().is_empty(), |el| {
                            el.child(
                                TextView::markdown("modrinth-readme", details.readme.clone())
                                    .selectable(true)
                                    .scrollable(false)
                                    .link(|link, _| {
                                        safe_https(link.url.as_str()).map(|_| link.clone())
                                    })
                                    .on_link_click(|url, _, _, cx| {
                                        if let Some(url) = safe_https(url.as_str()) {
                                            cx.open_url(url.as_str());
                                        }
                                    })
                                    .image_source(|uri| image_source(uri.to_string().into())),
                            )
                        }),
                )
            }
        }
    }
}

/// Any public HTTPS image, fetched with the same checks as Modrinth's pictures
/// (GPUI itself has no HTTP client, so a plain URL would never load).
pub(in crate::desktop) fn remote_image(url: impl Into<SharedString>) -> ImageSource {
    image_source(url.into())
}

fn show_image(image: GalleryImage, window: &mut Window, cx: &mut App) {
    window.open_tray(cx, move |dialog, window, cx| {
        let p = Palette::of(cx);
        let viewport = window.viewport_size();
        let room_w = f32::from(viewport.width - px(96.)).max(200.);
        let room_h = f32::from(viewport.height - px(200.)).max(120.);
        let url: SharedString = image.url.as_str().to_owned().into();
        // Fit the picture into the window at its own aspect ratio and make the tray
        // exactly that wide, so there are no empty bands beside or under it.
        let (width, height) = match loaded_size(&url, window, cx) {
            Some((w, h)) => {
                let scale = (room_w / w).min(room_h / h).min(2.);
                (w * scale, h * scale)
            }
            None => (room_w.min(720.), room_h.min(405.)),
        };
        let inset = Metrics::TRAY_TEXT_INSET * 2.;
        dialog
            .width(px(width + inset))
            .title(image.title.clone())
            .child(
                column()
                    .gap_2()
                    .child(preview(&image, px(height), p))
                    .when(!image.description.is_empty(), |el| {
                        el.child(div().text_color(p.muted).child(image.description.clone()))
                    }),
            )
    });
}

fn preview(image: &GalleryImage, height: Pixels, p: Palette) -> Div {
    div()
        .w_full()
        .h(height)
        .rounded(px(IMAGE_RADIUS))
        .overflow_hidden()
        .child(
            img(image_source(image.url.as_str().to_owned().into()))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .with_loading(move || image_label("Loading Image…", p.muted).into_any_element())
                .with_fallback(move || {
                    image_label("Image Unavailable", p.muted).into_any_element()
                }),
        )
}

fn image_label(label: &'static str, color: Hsla) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(color)
        .child(label)
}

pub(super) fn avatar(project: &Project, size: f32, cx: &App) -> Div {
    let p = Palette::of(cx);
    let initial: SharedString = project
        .title
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .collect::<String>()
        .into();
    let placeholder = move |initial: SharedString| {
        typography(TypeRole::Label)
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.inset)
            .text_color(p.muted)
            .child(initial)
    };
    div()
        .size(px(size))
        .flex_shrink_0()
        .overflow_hidden()
        .rounded(px(IMAGE_RADIUS))
        .child(if let Some(url) = &project.icon {
            img(image_source(url.clone().into()))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .with_loading({
                    let initial = initial.clone();
                    move || placeholder(initial.clone()).into_any_element()
                })
                .with_fallback(move || placeholder(initial.clone()).into_any_element())
                .into_any_element()
        } else {
            placeholder(initial).into_any_element()
        })
}

fn link_button(id: &'static str, label: &'static str, url: Url) -> Button {
    Button::new(id)
        .label(label)
        .ghost()
        .rounded_full()
        .compact()
        .on_click(move |_, _, cx| cx.open_url(url.as_str()))
}

/// Downloads, followers, where it runs and its categories as small pills.
fn metadata(value: &Value, follows: &str, cx: &App) -> Div {
    let p = Palette::of(cx);
    let side = match (text(value, "clientSide"), text(value, "serverSide")) {
        ("required", "required") => Some("Client and server"),
        ("required", _) => Some("Client required"),
        (_, "required") => Some("Server side"),
        ("optional", "unsupported") => Some("Client only"),
        ("unsupported", "optional") => Some("Server only"),
        ("optional", "optional") => Some("Client or server"),
        _ => None,
    };
    let chip = move |label: String, strong: bool| {
        TypeRole::Footnote
            .style(div())
            .font_weight(FontWeight::MEDIUM)
            .px(px(10.))
            .py(px(4.))
            .rounded_full()
            .bg(if strong { p.control } else { p.background })
            .text_color(if strong { p.text } else { p.muted })
            .child(label)
    };
    row()
        .gap_2()
        .flex_wrap()
        .children(
            value["downloads"]
                .as_u64()
                .map(|n| chip(format!("↓ {} downloads", compact(n)), true)),
        )
        .children(
            value[follows]
                .as_u64()
                .map(|n| chip(format!("♥ {}", compact(n)), true)),
        )
        .children(side.map(|side| chip(side.to_owned(), true)))
        .children(
            rows(&value["categories"])
                .iter()
                .filter_map(Value::as_str)
                .take(6)
                .map(|category| chip(category.replace('-', " "), false)),
        )
}

pub(super) fn compact(value: u64) -> String {
    for (limit, unit) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if value >= limit {
            return format!("{:.1}{unit}", value as f64 / limit as f64);
        }
    }
    value.to_string()
}

// Keep native Markdown/HTML formatting, but discard active containers before display.
// Links and image sources, including those from benign HTML, have separate URL policies.
fn sanitize_readme(body: &str) -> String {
    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut cleaned = String::new();
    let mut copied = 0;
    for (event, range) in Parser::new_ext(body, options).into_offset_iter() {
        let (Event::Html(html) | Event::InlineHtml(html)) = event else {
            continue;
        };
        let tag = html
            .trim_start()
            .strip_prefix('<')
            .unwrap_or_default()
            .trim_start_matches('/');
        let end = tag
            .find(|ch: char| !ch.is_ascii_alphabetic())
            .unwrap_or(tag.len());
        if [
            "script", "style", "iframe", "object", "embed", "link", "meta", "base", "form",
            "input", "svg",
        ]
        .iter()
        .any(|active| tag[..end].eq_ignore_ascii_case(active))
            && range.start >= copied
        {
            cleaned.push_str(&body[copied..range.start]);
            cleaned.push('\n');
            copied = range.end;
        }
    }
    cleaned.push_str(&body[copied..]);
    cleaned
}
