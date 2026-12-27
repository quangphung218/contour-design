//! The colour controls of the Edit strip (#696): the colours of the page as
//! swatches, one Tab stop with the arrow keys in it; "+" opens the others and
//! a field for a colour code. Which colours and in what order is in
//! [`crate::page_colors`].

use super::api;
use super::edit_preview::{Look, look, styles_before, value_styles};
use super::edit_strip::{StyleField, color_input, put_back, tried, try_value, value_of};
use super::focus::roving;
use super::icons::{Glyph, icon};
use super::manual_edit::Manual;
use super::menu_scrim::MenuFocus;
use super::studio::StudioCtx;
use super::tasks::live;
use crate::element_name::ElementName;
use crate::i18n::{T, rebrand, t};
use crate::page_colors::{self, DesignColors, Named, Row, Swatch};
use crate::strip;
use leptos::either::Either;
use leptos::ev;
use leptos::html::Div;
use leptos::prelude::*;
use od_contracts::DesignSystemSummary;
use serde::Deserialize;
use wasm_bindgen::JsCast;

/// What the strip reads of `GET /api/design-systems/{id}/kit`.
#[derive(Deserialize)]
struct Kit {
    summary: DesignSystemSummary,
    #[serde(default)]
    palette: Vec<KitColor>,
    #[serde(default)]
    tokens: Vec<KitToken>,
}

#[derive(Deserialize)]
struct KitColor {
    name: String,
    hex: String,
}

#[derive(Deserialize)]
struct KitToken {
    name: String,
    value: String,
    group: String,
}

impl Kit {
    fn colors(self) -> DesignColors {
        // With no colour named in its text, the kit names them by their code.
        let named = self.palette.into_iter().filter(|c| c.name != c.hex);
        let tokens = self.tokens.into_iter().filter(|t| t.group == "color");
        DesignColors {
            title: rebrand(&self.summary.title).into_owned(),
            names: named
                .map(|c| Named {
                    name: c.name,
                    value: c.hex,
                })
                .collect(),
            tokens: tokens
                .map(|t| Named {
                    name: t.name,
                    value: t.value,
                })
                .collect(),
        }
    }
}

/// Reads the colours of the project's design system while the strip is there.
/// Without them the colours have no name: nothing to say when it fails.
pub(super) fn read_design(ctx: StudioCtx) {
    let m = ctx.tools.manual;
    let id = Memo::new(move |_| {
        ctx.project
            .with(|p| p.as_ref().and_then(|p| p.design_system_id.clone()))
            .filter(|id| !id.is_empty())
    });
    Effect::new(move |_| {
        let Some(now) = id.get() else {
            m.set_design(None);
            return;
        };
        ctx.tasks.spawn(async move {
            let kit = api::get::<Kit>(&format!("/api/design-systems/{now}/kit")).await;
            if id.try_get_untracked().flatten().as_ref() == Some(&now) {
                m.set_design(kit.ok().map(Kit::colors));
            }
        });
    });
}

/// The gradient or picture that the background of `el` has, or had before a
/// colour was tried.
fn image_of(ctx: StudioCtx, el: &ElementName) -> Option<String> {
    ctx.tools.inspected.with(|i| {
        let seen = i.as_ref()?.seen(el)?;
        let was = seen.before.get(strip::BACKGROUND[1]);
        was.or(seen.image).filter(|image| *image != "none").cloned()
    })
}

pub(super) fn has_image(ctx: StudioCtx, el: &ElementName) -> bool {
    image_of(ctx, el).is_some()
}

/// The colour that `el` has for `prop`: the variable or the code that was
/// picked, else what the page shows.
fn color_now(ctx: StudioCtx, el: &ElementName, prop: &str) -> Swatch {
    let one = tried(ctx, el, prop).filter(|o| !o.unfollowed);
    let value = one.as_ref().map(|o| strip::plain_value(&o.value));
    let page = ctx.tools.inspected.with(|i| {
        let seen = i.as_ref()?.seen(el)?;
        // Just put back: the page has not answered yet.
        let was = seen.before.get(prop).filter(|_| one.is_none());
        was.or(seen.exact.get(prop)).cloned()
    });
    let code = value.filter(|v| v.starts_with('#') || *v == "transparent");
    Swatch {
        value: code
            .map(str::to_owned)
            .or(page)
            .unwrap_or_else(|| "transparent".to_owned()),
        var: value.and_then(page_colors::var_name).map(str::to_owned),
    }
}

/// The colour that the page has for `prop` of `el` with nothing tried.
fn color_before(ctx: StudioCtx, el: &ElementName, prop: &str) -> Option<String> {
    ctx.tools.inspected.with(|i| {
        let seen = i.as_ref()?.seen(el)?;
        seen.before.get(prop).or(seen.exact.get(prop)).cloned()
    })
}

/// What an element shows for a colour control.
#[derive(Clone, PartialEq)]
enum Has {
    /// Its gradient or picture: no colour took its place.
    Image(String),
    Color(Swatch),
}

/// What `el` has for the colour `prop`; `background`: its gradient or picture
/// comes first.
fn has(ctx: StudioCtx, el: &ElementName, prop: &str, background: bool) -> Has {
    let gone = || tried(ctx, el, strip::BACKGROUND[1]).is_some_and(|o| !o.unfollowed);
    match image_of(ctx, el).filter(|_| background && !gone()) {
        Some(image) => Has::Image(image),
        None => Has::Color(color_now(ctx, el, prop)),
    }
}

/// [`has`] of `el`, the element picked, first, and of each card that changes
/// with it, each once.
fn all_have(ctx: StudioCtx, el: &ElementName, prop: &str, background: bool) -> Vec<Has> {
    let mut all: Vec<Has> = Vec::new();
    for el in ctx.targets(el) {
        let one = has(ctx, &el, prop, background);
        let same = |o: &Has| match (o, &one) {
            (Has::Color(a), Has::Color(b)) => a.value == b.value,
            (a, b) => a == b,
        };
        if !all.iter().any(same) {
            all.push(one);
        }
    }
    all
}

/// How a swatch is painted. A picture is drawn as an icon: the app loads
/// nothing that a page names.
pub(super) fn chip(color: Option<&str>, image: Option<&str>) -> AnyView {
    let none = color == Some("transparent");
    let drawn = image.and_then(page_colors::gradient).map(str::to_owned);
    let picture = (image.is_some() && drawn.is_none()).then(|| icon(Glyph::Image));
    let color = color.filter(|_| !none).map(str::to_owned);
    view! {
        <span class="strip-chip" class:none=none aria-hidden="true">
            <span class="strip-paint" style:background-color=color style:background-image=drawn>{picture}</span>
        </span>
    }
    .into_any()
}

/// What a swatch is called: by the design system, by its variable, else by
/// its code.
fn name_of(ctx: StudioCtx, swatch: &Swatch) -> String {
    let named = ctx.tools.manual.design.with(|d| {
        d.as_ref()
            .and_then(|d| d.name_of(&swatch.value).map(str::to_owned))
    });
    let var = || {
        let name = swatch.var.as_ref()?.trim_start_matches('-');
        Some(name.replace(['-', '_'], " "))
    };
    named.or_else(var).unwrap_or_else(|| swatch.value.clone())
}

/// One radio of a group of colours. `look`: shows it on the page.
fn radio(
    m: Manual,
    (name, testid): (String, String),
    paint: AnyView,
    // The one that the element has; one of those that its cards have.
    (on, used): (Signal<bool>, Signal<bool>),
    stop: Signal<bool>,
    look: Callback<Look>,
    pick: impl Fn() + 'static,
) -> impl IntoView {
    view! {
        <button class="strip-swatch" class:in-use=move || used.get() role="radio" aria-label=name.clone() data-tip=name data-testid=testid
            aria-checked=move || on.get().to_string() tabindex=move || roving(stop.get())
            on:mouseenter=move |_| look.run(Look::Enter) on:mousemove=move |_| look.run(Look::Move) on:mouseleave=move |_| look.run(Look::Leave)
            on:focus=move |_| look.run(Look::Focus) on:blur=live(move |_| look.run(Look::Blur))
            on:click=move |_| {
                pick();
                m.preview.end();
            }>
            {paint}
        </button>
    }
}

/// The control of the colour `props[0]` of `el`; a background has its
/// gradient or picture in `props` too.
pub(super) fn color_field(
    ctx: StudioCtx,
    el: &ElementName,
    props: &'static [&'static str],
    label: T,
    refused: RwSignal<bool>,
) -> impl IntoView + use<> {
    let m = ctx.tools.manual;
    let prop = props[0];
    let background = props.len() > 1;
    let el = StoredValue::new(el.clone());
    let now = Memo::new(move |_| el.with_value(|el| color_now(ctx, el, prop)));
    let targets = Memo::new(move |_| el.with_value(|el| ctx.targets(el)));
    // The first gradient or picture among them.
    let image = Memo::new(move |_| {
        let of = |el: &ElementName| image_of(ctx, el);
        background
            .then(|| targets.with(|all| all.iter().find_map(of)))
            .flatten()
    });
    // More than one: they are mixed, and none is checked.
    let used = Memo::new(move |_| el.with_value(|el| all_have(ctx, el, prop, background)));
    let mixed = Memo::new(move |_| used.with(|u| u.len() > 1));
    let has_images = move || used.with(|u| u.iter().any(|h| matches!(h, Has::Image(_))));
    // The gradient is what the page shows: no colour took its place.
    let image_on = Memo::new(move |_| !mixed.get() && has_images());
    let wrap = NodeRef::<Div>::new();
    let size = super::studio::observe_size(wrap);
    // Drawn before its width is known, the row would be drawn again with
    // fewer swatches, and a press on one would land on the next.
    let measured = Memo::new(move |_| size.get().0 > 0.0);
    let places = Memo::new(move |_| page_colors::places(size.get().0));
    let row = Memo::new(move |_| {
        let room =
            places.get() - usize::from(background) - usize::from(image.with(Option::is_some));
        let had = m
            .colors
            .with(|c| c.as_ref().and_then(|c| c.first.get(prop).cloned()))
            .or_else(|| el.with_value(|el| color_before(ctx, el, prop)))
            .unwrap_or_default();
        let mut hads = vec![had];
        for el in targets.get().iter().skip(1) {
            let had = color_before(ctx, el, prop).unwrap_or_default();
            if !hads.contains(&had) {
                hads.push(had);
            }
        }
        m.colors.with(|c| {
            let all = c.as_ref().map_or(&[][..], |c| &c.all);
            now.with(|now| page_colors::row(all, &hads, now, room))
        })
    });
    let none_on = Signal::derive(move || {
        background
            && !mixed.get()
            && !image_on.get()
            && now.with(|n| n.var.is_none() && n.value == "transparent")
    });
    let at = Memo::new(move |_| {
        (!image_on.get() && !mixed.get())
            .then(|| row.with(|r| now.with(|n| page_colors::chosen(&r.shown, n))))
            .flatten()
    });
    // Those that have a dot while they are mixed.
    let dots = Memo::new(move |_| {
        let colors = used.with(|u| {
            let color = |h: &Has| match h {
                Has::Color(c) => Some(c.clone()),
                Has::Image(_) => None,
            };
            u.iter().filter_map(color).collect::<Vec<_>>()
        });
        row.with(|r| {
            let at = |c: &Swatch| page_colors::chosen(&r.shown, c);
            let mixed = mixed.get();
            colors
                .iter()
                .filter(|_| mixed)
                .filter_map(at)
                .collect::<Vec<_>>()
        })
    });
    let none_used = Signal::derive(move || {
        let none = |h: &Has| matches!(h, Has::Color(c) if c.value == "transparent");
        mixed.get() && used.with(|u| u.iter().any(none))
    });
    let image_used = Signal::derive(move || mixed.get() && has_images());
    let unused = Signal::derive(|| false);
    // With none checked, Tab goes to the first.
    let nothing = Signal::derive(move || !none_on.get() && !image_on.get() && at.get().is_none());

    let pick = move |s: &Swatch| {
        let el = el.get_value();
        let all = targets.get_untracked();
        let had =
            |el: &ElementName| untrack(|| color_before(ctx, el, prop)).as_ref() == Some(&s.value);
        refused.set(false);
        // The one it had: no change. With nothing tried, what the page shows may
        // be its `:hover` until it was read at rest, so the colour is set.
        let changed = untrack(|| {
            let one = |el: &ElementName| props.iter().any(|p| tried(ctx, el, p).is_some());
            all.iter().any(one)
        });
        if (changed || m.at_rest.get_value())
            && all.iter().all(had)
            && image.with_untracked(Option::is_none)
        {
            put_back(ctx, &el, props);
        } else {
            refused.set(!try_value(ctx, &el, props, &s.css()));
        }
    };
    // A colour rested on shows as a press would set it.
    let show = move |value: String, on: Signal<bool>| {
        el.with_value(|el| {
            look(
                ctx,
                el,
                move || on.get(),
                move |el| value_styles(ctx, el, props, &value),
            )
        })
    };
    let none = background.then(|| {
        let clear = Swatch {
            value: "transparent".to_owned(),
            var: None,
        };
        radio(
            m,
            (t(T::EditNoColour).to_owned(), format!("manual-none-{prop}")),
            chip(Some("transparent"), None),
            (none_on, none_used),
            Signal::derive(move || none_on.get() || nothing.get()),
            show(clear.css(), none_on),
            move || pick(&clear),
        )
    });
    let present = move || {
        image.get().map(|image| {
            let before = el.with_value(|el| {
                look(
                    ctx,
                    el,
                    move || image_on.get(),
                    move |el| styles_before(ctx, el, props),
                )
            });
            radio(
                m,
                (
                    t(T::EditBackgroundNow).to_owned(),
                    format!("manual-image-{prop}"),
                ),
                chip(None, Some(&image)),
                (image_on.into(), image_used),
                image_on.into(),
                before,
                move || {
                    refused.set(false);
                    put_back(ctx, &el.get_value(), props);
                },
            )
        })
    };
    let shown = Memo::new(move |_| {
        if measured.get() {
            row.with(|r| r.shown.clone())
        } else {
            Vec::new()
        }
    });
    let swatches = move || {
        let list = shown.get();
        list.into_iter()
            .enumerate()
            .map(|(i, s)| {
                let on = Signal::derive(move || at.get() == Some(i));
                let dot = Signal::derive(move || dots.with(|d| d.contains(&i)));
                let stop =
                    Signal::derive(move || on.get() || (i == 0 && !background && nothing.get()));
                radio(
                    m,
                    (name_of(ctx, &s), format!("manual-color-{prop}")),
                    chip(Some(&s.value), None),
                    (on, dot),
                    stop,
                    show(s.css(), on),
                    move || pick(&s),
                )
            })
            .collect_view()
    };

    // The swatches that come would push "+" away from under a press.
    let waiting = move || !measured.get() || m.colors.with(Option::is_none);
    let open = RwSignal::new(false);
    let menu = NodeRef::<Div>::new();
    close_and_keep(open, wrap);
    let more = move || {
        let Row { more, .. } = row.get_untracked();
        if more.is_empty() {
            return view! { <p class="strip-colors-none">{t(T::EditNoMoreColours)}</p> }.into_any();
        }
        view! {
            <div class="strip-colors-grid" role="radiogroup" aria-label=t(T::EditColoursHere) data-testid="manual-more-colors"
                on:keydown=move |ev| m.preview.arrows(&ev)>
                {more.into_iter().enumerate().map(|(i, s)| radio(
                    m,
                    (name_of(ctx, &s), "manual-other-color".to_owned()),
                    chip(Some(&s.value), None),
                    (unused, unused),
                    Signal::derive(move || i == 0),
                    show(s.css(), Signal::derive(|| false)),
                    move || {
                        pick(&s);
                        open.set(false);
                    },
                )).collect_view()}
            </div>
        }
        .into_any()
    };
    // As hex, unless the user typed it another way.
    let code = Memo::new(move |_| {
        el.with_value(|el| {
            if mixed.get() {
                String::new()
            } else if tried(ctx, el, prop).is_some() {
                value_of(ctx, el, prop)
            } else {
                now.with(|n| n.value.clone())
            }
        })
    });
    view! {
        <div class="strip-colors" node_ref=wrap on:focusout=live(move |ev| leaves(&ev, open, wrap))>
            <div class="strip-swatches" role="radiogroup" aria-label=t(label) data-testid=format!("manual-colors-{prop}")
                on:keydown=move |ev| m.preview.arrows(&ev)>
                {none}
                {present}
                {swatches}
            </div>
            <button class="strip-swatch strip-more" class:waiting=waiting tabindex="0" aria-label=t(T::EditMoreColours) data-tip=t(T::EditMoreColours) aria-haspopup="dialog"
                aria-expanded=move || open.get().to_string() data-testid=format!("manual-more-{prop}")
                on:click=move |ev| {
                    focus_pressed(&ev);
                    open.update(|o| *o = !*o);
                }>
                {icon(Glyph::Add)}
            </button>
            <Show when=move || open.get()>
                {super::edit_menu::keep_clear(ctx, menu)}
                <MenuFocus menu=menu on_close=move || {
                    // Esc: what was being typed is not a change.
                    m.typed.set(None);
                    open.set(false);
                }/>
                <div class="popover up left strip-colors-pop" role="dialog" aria-label=t(T::EditColoursHere) data-testid="manual-colors-pop" node_ref=menu>
                    <span class="strip-colors-title">{t(T::EditColoursHere)}</span>
                    {more()}
                    <div class="strip-colors-code">
                        {el.with_value(|el| color_input(ctx, el, prop, T::EditMoreColours, format!("manual-style-{prop}-picker"), refused))}
                        <StyleField ctx=ctx el=el.get_value() props=props label=T::EditColourCode testid=format!("manual-style-{prop}") refused=refused shown=code
                            entered=Callback::new(move |()| {
                                if !refused.get_untracked() {
                                    open.set(false);
                                }
                            })/>
                    </div>
                </div>
            </Show>
        </div>
    }
}

/// Focuses the button pressed. WebKit does not: Esc in the menu that it opens
/// would have nothing to go back to.
pub(super) fn focus_pressed(ev: &web_sys::MouseEvent) {
    let button = event_target::<web_sys::Element>(ev)
        .closest("button")
        .ok()
        .flatten()
        .and_then(|b| b.dyn_into::<web_sys::HtmlElement>().ok());
    if let Some(button) = button {
        let _ = button.focus();
    }
}

/// Closes `open` as the focus goes from `wrap` to another control: Tab from
/// the last field, say. A press closes it too, and tries what is typed
/// ([`close_and_keep`]).
pub(super) fn leaves(ev: &web_sys::FocusEvent, open: RwSignal<bool>, wrap: NodeRef<Div>) {
    let to = ev
        .related_target()
        .and_then(|t| t.dyn_into::<web_sys::Node>().ok());
    let inside = |to: &web_sys::Node| wrap.get_untracked().is_some_and(|w| w.contains(Some(to)));
    if open.get_untracked() && to.is_some_and(|to| !inside(&to)) {
        open.set(false);
    }
}

/// Closes `open` on a press outside `wrap`, in the page too. A code being
/// typed is tried first: the press may be on Save.
pub(super) fn close_and_keep(open: RwSignal<bool>, wrap: NodeRef<Div>) {
    let close = move || {
        let field = document()
            .active_element()
            .filter(|el| wrap.get_untracked().is_some_and(|w| w.contains(Some(el))))
            .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok());
        if let Some(field) = field {
            let _ = field.blur();
        }
        open.set(false);
    };
    let down = window_event_listener(ev::mousedown, move |e| {
        let inside = || {
            let to = e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok());
            wrap.get_untracked()
                .is_some_and(|w| w.contains(to.as_ref()))
        };
        if open.get_untracked() && !inside() {
            close();
        }
    });
    // A press in the page takes the focus to its frame.
    let left = window_event_listener(ev::blur, move |_| {
        let framed = document()
            .active_element()
            .is_some_and(|el| el.tag_name() == "IFRAME");
        if open.get_untracked() && framed {
            close();
        }
    });
    on_cleanup(move || {
        down.remove();
        left.remove();
    });
}

/// "Hard to read here", while the text of `el` is.
pub(super) fn hard_to_read(ctx: StudioCtx, el: &ElementName) -> impl IntoView + use<> {
    let el = el.clone();
    let hard = Memo::new(move |_| {
        ctx.tools.inspected.with(|i| {
            i.as_ref()
                .filter(|i| i.el == el)
                .and_then(|i| i.contrast)
                .is_some_and(|c| c.ratio < c.needs)
        })
    });
    move || {
        hard.get().then(|| {
            view! {
                <span class="strip-note warn strip-hard" data-testid="manual-hard-to-read" title=t(T::EditHardToRead)>
                    {icon(Glyph::Warning)}
                    <span class="strip-note-words strip-long">{t(T::EditHardToRead)}</span>
                    <span class="strip-short" aria-hidden="true">{t(T::EditHardShort)}</span>
                </span>
            }
        })
    }
}

/// What the design system calls the colour that `el` has; "Mixed" where the
/// cards that change with it have others.
pub(super) fn color_name(
    ctx: StudioCtx,
    el: &ElementName,
    prop: &'static str,
) -> impl IntoView + use<> {
    let el = el.clone();
    let background = prop == strip::BACKGROUND[0];
    let mixed = {
        let el = el.clone();
        Memo::new(move |_| all_have(ctx, &el, prop, background).len() > 1)
    };
    let name = Memo::new(move |_| {
        let now = color_now(ctx, &el, prop);
        ctx.tools.manual.design.with(|d| {
            let d = d.as_ref()?;
            let name = d.name_of(&now.value)?;
            Some(format!("{name}, {}", d.title))
        })
    });
    move || {
        if mixed.get() {
            let words = view! {
                <span class="strip-mixed" data-testid=format!("manual-mixed-{prop}")>{t(T::EditMixed)}</span>
            };
            return Some(Either::Left(words));
        }
        name.get().map(|name| {
            Either::Right(view! { <span class="strip-color-name" data-testid="manual-color-name" title=name.clone()>{name.clone()}</span> })
        })
    }
}
