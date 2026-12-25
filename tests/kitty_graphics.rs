//! The kitty graphics protocol, and APC extraction from the byte stream.

use alef_term::term::{Terminal, Vt};

fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

fn term() -> (Terminal, Vt) {
    let mut t = Terminal::new(10, 40, 100);
    t.set_cell_px(8.0, 16.0);
    (t, Vt::new())
}

#[test]
fn transmits_and_displays_raw_rgba() {
    let (mut t, mut vt) = term();
    // 2x2 red, fully opaque.
    let px: Vec<u8> = std::iter::repeat([255u8, 0, 0, 255]).take(4).flatten().collect();
    let seq = format!("\x1b_Ga=T,f=32,s=2,v=2;{}\x1b\\", b64(&px));
    vt.feed(&mut t, seq.as_bytes());

    assert_eq!(t.images.len(), 1);
    let img = &t.images[0].image;
    assert_eq!((img.width, img.height), (2, 2));
    assert_eq!(&img.rgba[..4], &[255, 0, 0, 255]);
}

#[test]
fn rgb_without_alpha_becomes_opaque() {
    let (mut t, mut vt) = term();
    let px: Vec<u8> = std::iter::repeat([0u8, 0, 255]).take(4).flatten().collect();
    let seq = format!("\x1b_Ga=T,f=24,s=2,v=2;{}\x1b\\", b64(&px));
    vt.feed(&mut t, seq.as_bytes());
    let img = &t.images[0].image;
    assert_eq!(&img.rgba[..4], &[0, 0, 255, 255]);
}

#[test]
fn a_chunked_payload_is_reassembled() {
    let (mut t, mut vt) = term();
    let px: Vec<u8> = std::iter::repeat([0u8, 255, 0, 255]).take(4).flatten().collect();
    let all = b64(&px);
    let (a, b) = all.split_at(8);
    // m=1 on every chunk but the last.
    vt.feed(&mut t, format!("\x1b_Ga=T,f=32,s=2,v=2,m=1;{a}\x1b\\").as_bytes());
    assert!(t.images.is_empty(), "nothing placed until the last chunk");
    vt.feed(&mut t, format!("\x1b_Gm=0;{b}\x1b\\").as_bytes());
    assert_eq!(t.images.len(), 1);
    assert_eq!(&t.images[0].image.rgba[..4], &[0, 255, 0, 255]);
}

#[test]
fn apc_is_stripped_and_surrounding_text_still_prints() {
    // vte swallows APC without a callback, so the sequence is pulled out of the
    // stream first — the text either side must be unaffected.
    let (mut t, mut vt) = term();
    let px: Vec<u8> = std::iter::repeat([1u8, 2, 3, 255]).take(1).flatten().collect();
    let seq = format!("before\x1b_Ga=T,f=32,s=1,v=1;{}\x1b\\after", b64(&px));
    vt.feed(&mut t, seq.as_bytes());

    let text: String = (0..3)
        .map(|r| {
            t.grid.screen.rows[r].cells.iter().map(|c| c.ch).collect::<String>().trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("|");
    assert!(text.starts_with("before"), "text before the image: {text}");
    assert!(text.contains("after"), "text after the image: {text}");
    assert_eq!(t.images.len(), 1);
}

#[test]
fn an_apc_split_across_feeds_still_works() {
    // The PTY hands us arbitrary chunks, so a sequence can be cut anywhere.
    let (mut t, mut vt) = term();
    let px: Vec<u8> = std::iter::repeat([9u8, 9, 9, 255]).take(1).flatten().collect();
    let seq = format!("\x1b_Ga=T,f=32,s=1,v=1;{}\x1b\\", b64(&px));
    let bytes = seq.as_bytes();
    for cut in [1usize, 2, 5, bytes.len() - 1] {
        let (mut t, mut vt) = term();
        vt.feed(&mut t, &bytes[..cut]);
        vt.feed(&mut t, &bytes[cut..]);
        assert_eq!(t.images.len(), 1, "split at {cut} lost the image");
    }
    let _ = (&mut t, &mut vt);
}

#[test]
fn delete_clears_placed_images() {
    let (mut t, mut vt) = term();
    let px: Vec<u8> = std::iter::repeat([1u8, 1, 1, 255]).take(1).flatten().collect();
    vt.feed(&mut t, format!("\x1b_Ga=T,f=32,s=1,v=1;{}\x1b\\", b64(&px)).as_bytes());
    assert_eq!(t.images.len(), 1);
    vt.feed(&mut t, b"\x1b_Ga=d\x1b\\");
    assert!(t.images.is_empty());
}

#[test]
fn a_png_payload_is_decoded() {
    // A minimal 1x1 opaque red PNG.
    let png: Vec<u8> = {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 1, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[255, 0, 0, 255]).unwrap();
        }
        out
    };
    let (mut t, mut vt) = term();
    vt.feed(&mut t, format!("\x1b_Ga=T,f=100;{}\x1b\\", b64(&png)).as_bytes());
    assert_eq!(t.images.len(), 1);
    assert_eq!((t.images[0].image.width, t.images[0].image.height), (1, 1));
    assert_eq!(&t.images[0].image.rgba[..4], &[255, 0, 0, 255]);
}

#[test]
fn malformed_graphics_commands_are_ignored() {
    let (mut t, mut vt) = term();
    vt.feed(&mut t, b"\x1b_Ga=T,f=32,s=99999,v=99999;!!!\x1b\\");
    vt.feed(&mut t, b"\x1b_G\x1b\\");
    vt.feed(&mut t, b"\x1b_Gnonsense\x1b\\");
    vt.feed(&mut t, b"\x1b_Xnot ours\x1b\\");
    assert!(t.images.is_empty());
    // And the terminal still works.
    vt.feed(&mut t, b"ok");
    let l: String = t.grid.screen.rows[0].cells.iter().map(|c| c.ch).collect();
    assert!(l.starts_with("ok"));
}

fn send(t: &mut Terminal, vt: &mut Vt, control: &str, data: &[u8]) -> String {
    vt.feed(t, format!("\x1b_G{control};{}\x1b\\", b64(data)).as_bytes());
    String::from_utf8(std::mem::take(&mut t.replies)).unwrap()
}

fn png(color: png::ColorType, depth: png::BitDepth, (w, h): (u32, u32), data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(color);
    enc.set_depth(depth);
    if color == png::ColorType::Indexed {
        enc.set_palette(vec![255, 0, 0, 0, 0, 255]);
    }
    enc.write_header().unwrap().write_image_data(data).unwrap();
    out
}

#[test]
fn a_query_is_answered_and_draws_nothing() {
    let (mut t, mut vt) = term();
    // The probe programs send to find out whether images work at all.
    assert_eq!(send(&mut t, &mut vt, "i=31,s=1,v=1,a=q,t=d,f=24", &[0, 0, 0]), "\x1b_Gi=31;OK\x1b\\");
    assert!(t.images.is_empty(), "the probe image must not appear");
    assert_eq!((t.grid.screen.cursor.row, t.grid.screen.cursor.col), (0, 0));
    // What is not supported is refused, so programs pick another way.
    for control in ["i=32,s=1,v=1,a=q,t=f,f=24", "i=32,s=1,v=1,a=T,U=1,f=24", "i=32,a=f,s=1,v=1,f=24"] {
        let answer = send(&mut t, &mut vt, control, &[0, 0, 0]);
        assert!(answer.starts_with("\x1b_Gi=32;ENOTSUP"), "{control}: {answer:?}");
    }
    assert!(t.images.is_empty());
    // No answer without an id, or when asked to be quiet.
    assert_eq!(send(&mut t, &mut vt, "a=T,s=1,v=1,f=24", &[0, 0, 0]), "");
    assert_eq!(send(&mut t, &mut vt, "a=q,i=1,q=1,s=1,v=1,f=24", &[0, 0, 0]), "");
    assert_eq!(send(&mut t, &mut vt, "a=q,i=1,q=2,s=1,v=1,f=99", &[0, 0, 0]), "");
}

#[test]
fn a_stored_image_can_be_placed_moved_and_deleted_by_id() {
    let (mut t, mut vt) = term();
    send(&mut t, &mut vt, "a=t,i=5,s=1,v=1,f=24", &[9, 8, 7]);
    assert!(t.images.is_empty(), "storing does not show it");
    assert_eq!(send(&mut t, &mut vt, "a=p,i=5,p=1", &[]), "\x1b_Gi=5,p=1;OK\x1b\\");
    send(&mut t, &mut vt, "a=p,i=5,p=2", &[]);
    assert_eq!(t.images.len(), 2);
    assert_eq!(&t.images[0].image.rgba[..], &[9, 8, 7, 255]);
    // The same placement again moves it rather than adding another.
    send(&mut t, &mut vt, "a=p,i=5,p=1", &[]);
    assert_eq!(t.images.len(), 2);
    send(&mut t, &mut vt, "a=T,i=6,s=1,v=1,f=24", &[1, 1, 1]);
    send(&mut t, &mut vt, "a=d,d=i,i=5", &[]);
    assert_eq!(t.images.iter().map(|p| p.ids.unwrap().0).collect::<Vec<_>>(), [6]);
    assert!(send(&mut t, &mut vt, "a=p,i=77", &[]).contains("ENOENT"));
}

#[test]
fn an_image_is_scaled_to_the_cells_asked_for() {
    let (mut t, mut vt) = term(); // 8x16 cells
    let px = [[255u8, 0, 0, 255], [0, 0, 255, 255]].concat();
    send(&mut t, &mut vt, "a=T,f=32,s=2,v=1,c=2,r=1,C=1", &px);
    let img = &t.images[0].image;
    assert_eq!((img.width, img.height), (16, 16));
    assert_eq!((&img.rgba[..4], &img.rgba[60..64]), (&px[..4], &px[4..]));
    assert_eq!(t.grid.screen.cursor.row, 0, "C=1 leaves the cursor alone");
    // One dimension keeps the proportions, and shrinking averages.
    send(&mut t, &mut vt, "a=T,f=32,s=2,v=1,c=1", &px);
    assert_eq!((t.images[1].image.width, t.images[1].image.height), (8, 4));
    let half = t.images[0].image.scaled(1, 1);
    assert_eq!(half.rgba, [127, 0, 127, 255]);
}

#[test]
fn compressed_pixels_are_expanded() {
    use std::io::Write;
    let (mut t, mut vt) = term();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&[7; 12]).unwrap();
    send(&mut t, &mut vt, "a=T,o=z,f=24,s=2,v=2", &z.finish().unwrap());
    assert_eq!(&t.images[0].image.rgba[..4], &[7, 7, 7, 255]);
}

#[test]
fn every_kind_of_png_decodes_to_whole_pixels_and_draws() {
    use alef_term::{font::Fonts, render::{Canvas, DrawOpts, Renderer}};
    use png::{BitDepth::*, ColorType::*};
    for (color, depth, data, first) in [
        // Eight pixels in one byte: this used to come out an eighth as long as
        // the renderers expect, and take the whole application down.
        (Grayscale, One, vec![0b1000_0000; 8], [255, 255, 255, 255]),
        (Grayscale, Sixteen, vec![0x80; 128], [128, 128, 128, 255]),
        (Indexed, One, vec![0b0111_1111; 8], [255, 0, 0, 255]),
        (Rgb, Sixteen, vec![0x40; 384], [64, 64, 64, 255]),
        (GrayscaleAlpha, Eight, vec![200; 128], [200, 200, 200, 200]),
    ] {
        let (mut t, mut vt) = term();
        send(&mut t, &mut vt, "a=T,f=100", &png(color, depth, (8, 8), &data));
        let img = &t.images.first().unwrap_or_else(|| panic!("{color:?} {depth:?} was dropped")).image;
        assert_eq!(img.rgba.len(), 8 * 8 * 4, "{color:?} {depth:?}");
        assert_eq!(&img.rgba[..4], &first, "{color:?} {depth:?}");
        let mut buf = vec![0; 400 * 200];
        Renderer::new().draw(&mut Canvas { buf: &mut buf, width: 400, height: 200 }, &t,
            &mut Fonts::new(12.0, None).unwrap(), &DrawOpts::default());
    }
}

#[test]
fn the_end_of_an_image_split_across_reads_prints_nothing() {
    let (mut t, mut vt) = term();
    vt.feed(&mut t, b"\x1b_Ga=T,f=24,s=1,v=1,C=1;AAAA\x1b");
    assert_eq!(t.images.len(), 1, "the image does not wait for the last byte");
    vt.feed(&mut t, b"\\ok");
    let line: String = t.grid.screen.rows[0].cells.iter().map(|c| c.ch).collect();
    assert_eq!(line.trim_end(), "ok");
}

#[test]
fn clearing_the_screen_takes_a_picture_that_has_partly_scrolled_off() {
    for clear in ["\x1b[H\x1b[2J", "\x1b[H\x1b[J", "\x1b[H\x1b[2J\x1b[3J"] {
        let (mut t, mut vt) = term();
        // Six rows tall, its first two pushed into the history.
        send(&mut t, &mut vt, "a=T,f=24,s=1,v=96", &[200; 288]);
        vt.feed(&mut t, "\r\n".repeat(5).as_bytes());
        assert_eq!((t.images.len(), t.grid.scrolled), (1, 2));
        vt.feed(&mut t, clear.as_bytes());
        assert!(t.images.is_empty(), "{clear:?}");
    }
    // One wholly in the history stays there, until that is cleared too.
    let (mut t, mut vt) = term();
    send(&mut t, &mut vt, "a=T,f=24,s=1,v=16", &[200; 48]);
    vt.feed(&mut t, "\r\n".repeat(12).as_bytes());
    vt.feed(&mut t, b"\x1b[H\x1b[2J");
    assert_eq!(t.images.len(), 1);
    vt.feed(&mut t, b"\x1b[3J");
    assert!(t.images.is_empty());
}

#[test]
fn a_transfer_cut_short_does_not_swallow_the_next_command() {
    let px = [200u8; 12];
    // Interrupted after its first chunk; then a program clears the pictures.
    let (mut t, mut vt) = term();
    send(&mut t, &mut vt, "a=T,f=24,s=2,v=2,i=1", &px);
    assert_eq!(send(&mut t, &mut vt, "a=T,f=24,s=2,v=2,i=5,m=1", &px[..6]), "");
    assert_eq!(send(&mut t, &mut vt, "a=d", &[]), "", "no answer about the abandoned picture");
    assert!(t.images.is_empty());
    // Or shows one of its own.
    send(&mut t, &mut vt, "a=T,f=24,s=2,v=2,i=5,m=1", &px[..6]);
    assert_eq!(send(&mut t, &mut vt, "a=T,f=24,s=2,v=2,i=6", &px), "\x1b_Gi=6;OK\x1b\\");
    assert_eq!(t.images.len(), 1);
    // Chunks that repeat the keys of the first are still one picture.
    send(&mut t, &mut vt, "a=T,f=24,s=2,v=2,i=7,m=1", &px[..6]);
    assert_eq!(send(&mut t, &mut vt, "a=T,f=24,s=2,v=2,i=7,m=0", &px[6..]), "\x1b_Gi=7;OK\x1b\\");
}

#[test]
fn deleting_a_picture_brings_back_the_one_under_it() {
    let show = |ids: &[&str]| {
        let (mut t, mut vt) = term();
        for id in ids {
            send(&mut t, &mut vt, &format!("a=T,f=24,s=2,v=2,C=1{id}"), &[200; 12]);
        }
        (t, vt)
    };
    let (mut t, mut vt) = show(&[",i=1", ",i=2"]);
    send(&mut t, &mut vt, "a=d,d=i,i=2", &[]);
    assert_eq!(t.images.iter().map(|p| p.ids).collect::<Vec<_>>(), [Some((1, 0))]);
    let (mut t, mut vt) = show(&["", ",i=2"]);
    send(&mut t, &mut vt, "a=d,d=i,i=2", &[]);
    assert_eq!(t.images.len(), 1, "an unnamed one as well");
    // Frames of a video still replace each other.
    assert_eq!(show(&["", "", ""]).0.images.len(), 1);
    assert_eq!(show(&[",i=3", ",i=3", ",i=3"]).0.images.len(), 1);
}

#[test]
fn a_command_run_again_after_an_interruption_starts_over() {
    let (a, b) = ([10u8; 12], [90u8; 12]);
    let keys = "a=T,f=24,s=2,v=2,i=5";
    for again in ["a=T,f=24,s=2,v=2,i=5", "f=24,s=2,v=2,i=6,a=T", "i=7,f=24,s=2,v=2,a=T"] {
        let (mut t, mut vt) = term();
        // Two chunks of the first picture, then nothing more of it.
        send(&mut t, &mut vt, &format!("{keys},m=1"), &a[..3]);
        send(&mut t, &mut vt, "m=1", &a[3..6]);
        send(&mut t, &mut vt, &format!("{again},m=1"), &b[..6]);
        assert!(send(&mut t, &mut vt, "m=0", &b[6..]).ends_with(";OK\x1b\\"), "{again}");
        assert_eq!(t.images.len(), 1);
        assert!(t.images[0].image.rgba.chunks(4).all(|px| px[..3] == [90; 3]), "{again}: only the second picture");
    }
    // Sending without showing is the default, so it needs no `a`.
    let (mut t, mut vt) = term();
    send(&mut t, &mut vt, &format!("{keys},m=1"), &a[..6]);
    assert_eq!(send(&mut t, &mut vt, "f=24,s=2,v=2,i=6", &b), "\x1b_Gi=6;OK\x1b\\");
    assert_eq!(send(&mut t, &mut vt, "a=p,i=6", &[]), "\x1b_Gi=6;OK\x1b\\");
}

#[test]
fn a_picture_sent_again_under_its_id_replaces_every_copy() {
    // See-through frames, which would otherwise show the ones before.
    let (mut t, mut vt) = term();
    for shade in [10, 20, 30] {
        send(&mut t, &mut vt, "a=T,f=32,s=1,v=1,i=4,C=1", &[shade, 0, 0, 128]);
        vt.feed(&mut t, b"\x1b[5C");
    }
    assert_eq!(t.images.iter().map(|p| p.image.rgba[0]).collect::<Vec<_>>(), [30]);
    // Sent without being shown, it takes the old copies away all the same.
    send(&mut t, &mut vt, "a=t,f=32,s=1,v=1,i=4", &[40, 0, 0, 128]);
    assert!(t.images.is_empty());
}

#[test]
fn hidden_pictures_do_not_push_out_visible_ones() {
    let (mut t, mut vt) = term();
    send(&mut t, &mut vt, "a=T,f=24,s=2,v=2,i=999", &[7; 12]);
    // A player that numbers its frames, all at one spot.
    for frame in 1..=300 {
        send(&mut t, &mut vt, &format!("a=T,f=24,s=2,v=2,C=1,i={frame},q=2"), &[200; 12]);
    }
    let ids: Vec<u32> = t.images.iter().map(|p| p.ids.unwrap().0).collect();
    assert_eq!((ids[0], *ids.last().unwrap()), (999, 300));
    assert!(ids.len() < 10, "{} kept", ids.len());
}

#[test]
fn a_covered_picture_is_not_drawn_until_the_one_over_it_goes() {
    use alef_term::{font::Fonts, render::{DrawOpts, Renderer, Target}, color::Rgb, font::RasterGlyph, sixel::Image};
    /// Records which pictures are drawn.
    struct Pictures(Vec<u64>);
    impl Target for Pictures {
        fn width(&self) -> usize { 400 }
        fn height(&self) -> usize { 300 }
        fn clear(&mut self, _: Rgb) {}
        fn fill_rect(&mut self, _: f32, _: f32, _: f32, _: f32, _: Rgb) {}
        fn glyph(&mut self, _: &RasterGlyph, _: i32, _: i32, _: Rgb) {}
        fn image(&mut self, img: &Image, _: i32, _: i32) { self.0.push(img.id); }
    }
    let mut fonts = Fonts::new(14.0, None).unwrap();
    let mut drawn = |t: &Terminal| {
        let mut target = Pictures(Vec::new());
        Renderer::new().draw(&mut target, t, &mut fonts, &DrawOpts::default());
        target.0
    };
    let (mut t, mut vt) = term();
    for id in [1, 2] {
        send(&mut t, &mut vt, &format!("a=T,f=24,s=2,v=2,C=1,i={id}"), &[200; 12]);
    }
    let (under, over) = (t.images[0].image.id, t.images[1].image.id);
    assert_eq!(drawn(&t), [over]);
    send(&mut t, &mut vt, "a=d,d=i,i=2", &[]);
    assert_eq!(drawn(&t), [under]);
}
