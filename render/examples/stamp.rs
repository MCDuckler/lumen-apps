use p3k_render::overlay::*;
fn main() {
    let a = std::env::args().collect::<Vec<_>>();
    let i = image::open(&a[1]).unwrap().to_rgb8();
    let (w, h) = (i.width() as usize, i.height() as usize);
    let mut px = i.into_raw();
    date_stamp(&mut px, w, h, &a[3], &std::fs::read(STAMP_FONT).unwrap());
    image::RgbImage::from_raw(w as u32, h as u32, px).unwrap().save(&a[2]).unwrap();
}
