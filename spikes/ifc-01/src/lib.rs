//! IFC-01 spike: list the products in an IFC file and tessellate them with ifc-lite.
use ifc_lite_core::{EntityDecoder, EntityScanner, declared_schema_bounded, has_geometry_by_name};
use ifc_lite_core::is_subtype_of_for_schema;
#[cfg(feature = "geometry")]
use ifc_lite_geometry::GeometryRouter;

pub struct Product {
    pub id: u32,
    pub class: String,
    pub global_id: Option<String>,
    pub name: Option<String>,
}

pub fn products(bytes: &[u8]) -> (Option<String>, Vec<Product>) {
    let schema = declared_schema_bounded(bytes);
    let label = schema.clone().unwrap_or_default();
    let mut decoder = EntityDecoder::new(bytes);
    let mut scanner = EntityScanner::new(bytes);
    let mut out = Vec::new();
    while let Some((id, keyword, start, end)) = scanner.next_entity() {
        if !is_subtype_of_for_schema(&label, keyword, "IfcProduct") {
            continue;
        }
        let Ok(e) = decoder.decode_at(start, end) else { continue };
        out.push(Product {
            id,
            class: keyword.to_string(),
            global_id: e.get_string(0).map(str::to_string),
            name: e.get_string(2).map(str::to_string),
        });
    }
    (schema, out)
}

#[cfg(feature = "geometry")]
/// (meshed products, triangles, failures)
pub fn tessellate(bytes: &[u8], products: &[Product]) -> (usize, usize, usize) {
    let mut decoder = EntityDecoder::new(bytes);
    let router = GeometryRouter::with_units(bytes, &mut decoder);
    let (mut meshed, mut tris, mut failed) = (0, 0, 0);
    for p in products {
        if !has_geometry_by_name(&p.class) {
            continue;
        }
        let Ok(e) = decoder.decode_by_id(p.id) else { failed += 1; continue };
        match router.process_element(&e, &mut decoder) {
            Ok(m) if m.triangle_count() > 0 => { meshed += 1; tris += m.triangle_count(); }
            Ok(_) => {}
            Err(_) => failed += 1,
        }
    }
    (meshed, tris, failed)
}

/// For the wasm32 build: parse and tessellate the bytes at `ptr`, return the triangle count.
#[unsafe(no_mangle)]
pub extern "C" fn spike_triangles(ptr: *const u8, len: usize) -> usize {
    // SAFETY: the host passes a valid slice it owns.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let (_, ps) = products(bytes);
    #[cfg(feature = "geometry")]
    return tessellate(bytes, &ps).1;
    #[cfg(not(feature = "geometry"))]
    ps.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn spike_alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}
