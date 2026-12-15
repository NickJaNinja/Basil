use std::collections::BTreeMap;
use std::time::Instant;

fn main() {
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("read");
        let t = Instant::now();
        let (schema, ps) = ifc_spike::products(&bytes);
        let parse = t.elapsed();
        let t = Instant::now();
        let (meshed, tris, failed) = ifc_spike::tessellate(&bytes, &ps);
        let mesh = t.elapsed();
        let mut classes: BTreeMap<&str, usize> = BTreeMap::new();
        for p in &ps { *classes.entry(p.class.as_str()).or_default() += 1; }
        let missing_gid = ps.iter().filter(|p| p.global_id.is_none()).count();
        println!("== {path}: {} KB, schema {:?}", bytes.len() / 1024, schema);
        println!("   products {} (no GlobalId: {missing_gid}); list {:.1} ms", ps.len(), parse.as_secs_f64() * 1e3);
        println!("   meshed {meshed}, triangles {tris}, failed {failed}; tessellate {:.1} ms", mesh.as_secs_f64() * 1e3);
        println!("   classes {classes:?}");
        for p in ps.iter().take(4) {
            println!("   #{} {} {:?} {:?}", p.id, p.class, p.global_id, p.name);
        }
    }
}
