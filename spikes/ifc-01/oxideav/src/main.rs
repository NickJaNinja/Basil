use std::time::Instant;
fn main() {
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("read");
        let t = Instant::now();
        let step = match oxideav_ifc::parse_step(&bytes) {
            Ok(s) => s,
            Err(e) => { println!("== {path}: parse error {e}"); continue; }
        };
        let model = oxideav_ifc::Model::from_step(&step);
        let ps: Vec<_> = model.products().map(|p| (p.keyword().to_string(), p.global_id().map(str::to_string), p.name().map(str::to_string))).collect();
        let ms = t.elapsed().as_secs_f64() * 1e3;
        println!("== {path}: {} products in {ms:.1} ms; first {:?}", ps.len(), ps.first());
    }
}
