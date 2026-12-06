// The benchmark behind the "Long message list" finding in ADR 0001. It is not
// part of the workspace and is not compiled by CI. To run it, put this file in
// `src/main.rs` of a new package with these dependencies, then run
// `ICED_TEST_BACKEND=tiny-skia cargo run --release`:
//
//     [workspace]
//     [dependencies]
//     iced = { version = "0.14", default-features = false, features = ["advanced", "wgpu", "tiny-skia", "x11", "wayland", "image", "thread-pool"] }
//     iced_runtime = "0.14"
//
// It builds a scrollable column of N message rows, then times: the view, the
// first layout, a layout that keeps the widget tree of the last one, a draw, a
// wheel step plus draw, the rasterising of one 1100x720 frame, and a whole scroll
// step with a rebuild. Times depend on the machine; compare rows, not machines.

use std::time::{Duration, Instant};

use iced::advanced::clipboard;
use iced::advanced::renderer::{Headless, Style};
use iced_runtime::UserInterface;
use iced_runtime::user_interface::Cache;
use iced::widget::{column, container, row, scrollable, text};
use iced::{Color, Element, Event, Font, Length, Pixels, Point, Renderer, Size, Theme, mouse};

const WORDS: &[&str] = &[
    "hello", "world", "the", "quick", "brown", "fox", "jumps", "over", "lazy", "dog", "theme",
    "wallpaper", "blur", "glass", "message", "channel", "server", "rust", "iced", "native",
];

fn body(i: usize) -> String {
    // 3 to 60 words, deterministic.
    let count = 3 + (i * 37) % 58;
    (0..count)
        .map(|k| WORDS[(i * 7 + k * 13) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

fn message_row(i: usize) -> Element<'static, ()> {
    let avatar = container(text(format!("{}", i % 10)).size(14))
        .width(40)
        .height(40)
        .center_x(40)
        .center_y(40);
    row![
        avatar,
        column![
            row![text(format!("user{}", i % 50)).size(15), text("12:34").size(11)].spacing(8),
            text(body(i)).size(15),
        ]
        .spacing(2)
        .width(Length::Fill)
    ]
    .spacing(12)
    .padding(4)
    .into()
}

fn view(n: usize) -> Element<'static, ()> {
    scrollable(column((0..n).map(message_row)).spacing(6))
        .height(Length::Fill)
        .width(Length::Fill)
        .into()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn main() {
    let mut renderer: Renderer = iced::futures::executor::block_on(Renderer::new(
        Font::DEFAULT,
        Pixels(16.0),
        Some("tiny-skia"),
    ))
    .expect("renderer");
    let size = Size::new(1100.0, 720.0);
    let theme = Theme::Dark;
    let style = Style {
        text_color: Color::WHITE,
    };
    let mut clip = clipboard::Null;

    println!(
        "{:>7} | {:>9} | {:>11} | {:>11} | {:>9} | {:>11} | {:>9} | {:>9}",
        "rows", "view ms", "1st build", "cached build", "draw ms", "scroll+draw", "raster ms", "rebuild+scroll"
    );
    for n in [100_usize, 500, 1_000, 5_000, 10_000, 20_000, 50_000] {
        let t = Instant::now();
        let element = view(n);
        let view_ms = ms(t.elapsed());

        let t = Instant::now();
        let mut ui = UserInterface::build(element, size, Cache::default(), &mut renderer);
        let first = ms(t.elapsed());

        let t = Instant::now();
        ui.draw(&mut renderer, &theme, &style, mouse::Cursor::Unavailable);
        let draw = ms(t.elapsed());

        // Steady state: what the app pays each time the view is rebuilt, with the
        // widget tree kept from the last time.
        let mut cache = ui.into_cache();
        let mut cached = Duration::ZERO;
        let rounds = 3;
        for _ in 0..rounds {
            let element = view(n);
            let t = Instant::now();
            let built = UserInterface::build(element, size, cache, &mut renderer);
            cached += t.elapsed();
            cache = built.into_cache();
        }
        let element = view(n);
        let mut ui = UserInterface::build(element, size, cache, &mut renderer);

        // A wheel event over the list, then draw.
        let mut messages = Vec::new();
        let wheel = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -3.0 },
        });
        let cursor = mouse::Cursor::Available(Point::new(500.0, 300.0));
        let t = Instant::now();
        let _ = ui.update(&[wheel.clone()], cursor, &mut renderer, &mut clip, &mut messages);
        ui.draw(&mut renderer, &theme, &style, cursor);
        let scroll = ms(t.elapsed());

        let t = Instant::now();
        let _ = renderer.screenshot(Size::new(1100, 720), 1.0, Color::BLACK);
        let raster = ms(t.elapsed());

        // The whole price of one scroll step if the app reacts to scrolling:
        // new view, build on the old tree, update, draw.
        let cache = ui.into_cache();
        let t = Instant::now();
        let element = view(n);
        let mut ui = UserInterface::build(element, size, cache, &mut renderer);
        let _ = ui.update(&[wheel], cursor, &mut renderer, &mut clip, &mut messages);
        ui.draw(&mut renderer, &theme, &style, cursor);
        let all = ms(t.elapsed());

        println!(
            "{n:>7} | {view_ms:>9.2} | {first:>11.2} | {:>11.2} | {draw:>9.2} | {scroll:>11.2} | {raster:>9.2} | {all:>9.2}",
            ms(cached) / f64::from(rounds)
        );
    }
}
