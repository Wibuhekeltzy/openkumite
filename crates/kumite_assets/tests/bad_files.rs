//! Bad files found by fuzzing (`fuzz/`) and review: errors, never panics. A panic is caught natively (`from_glb`
//! turns it into an error), but not on the web: so any panic here fails the test, whatever `from_glb` returns.

#![allow(clippy::unwrap_used)] // tests: a failure stops them

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static PANICKED: AtomicBool = AtomicBool::new(false);

fn no_panic<T>(f: impl FnOnce() -> T) -> T {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| PANICKED.store(true, Ordering::SeqCst)));
    let r = f();
    std::panic::set_hook(hook);
    r
}

/// A glb of a JSON chunk and a binary one.
fn glb(json: &serde_json::Value, bin: &[u8]) -> Vec<u8> {
    let mut j = json.to_string().into_bytes();
    j.resize(j.len().next_multiple_of(4), b' ');
    let mut out = Vec::new();
    for w in [0x4654_6C67, 2, (28 + j.len() + bin.len()) as u32, j.len() as u32, 0x4E4F_534A] {
        out.extend(w.to_le_bytes());
    }
    out.extend(j);
    out.extend([bin.len() as u32, 0x004E_4942].iter().flat_map(|w| w.to_le_bytes()));
    out.extend(bin);
    out
}

/// The smallest model both loaders take: one triangle skinned to one joint, a 1×1 PNG, one rotation track.
fn model() -> (serde_json::Value, Vec<u8>) {
    let f = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    // a 1×1 RGBA PNG
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\nIDATx\x9cc\0\x01\0\0\x05\0\x01\r\n-\xb4\0\0\0\0IEND\xaeB`\x82".to_vec();
    let mut identity = [0.0; 16];
    identity[0..16].iter_mut().step_by(5).for_each(|x| *x = 1.0);
    let parts = [
        f(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]),
        f(&[0.; 6]),
        vec![0; 24],
        f(&[1., 0., 0., 0.].repeat(3)),
        [0u16, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect(),
        f(&identity),
        f(&[0.]),
        f(&[0., 0., 0., 1.]),
        png,
    ];
    let mut bin = Vec::new();
    let mut views = Vec::new();
    for p in &parts {
        views.push(serde_json::json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": p.len()}));
        bin.extend(p);
        bin.resize(bin.len().next_multiple_of(4), 0);
    }
    let acc = |view: usize, c: u32, count: usize, t: &str| serde_json::json!({"bufferView": view, "componentType": c, "count": count, "type": t});
    let mut accessors = vec![
        acc(0, 5126, 3, "VEC3"),
        acc(1, 5126, 3, "VEC2"),
        acc(2, 5123, 3, "VEC4"),
        acc(3, 5126, 3, "VEC4"),
        acc(4, 5123, 3, "SCALAR"),
        acc(5, 5126, 1, "MAT4"),
        acc(6, 5126, 1, "SCALAR"),
        acc(7, 5126, 1, "VEC4"),
    ];
    accessors[0]["min"] = serde_json::json!([0, 0, 0]);
    accessors[0]["max"] = serde_json::json!([1, 1, 0]);
    accessors[6]["min"] = serde_json::json!([0]);
    accessors[6]["max"] = serde_json::json!([0]);
    let json = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views,
        "accessors": accessors,
        "images": [{"bufferView": 8, "mimeType": "image/png"}],
        "textures": [{"source": 0}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1, "JOINTS_0": 2, "WEIGHTS_0": 3}, "indices": 4, "material": 0}]}],
        "nodes": [{"mesh": 0, "skin": 0}],
        "skins": [{"joints": [0], "inverseBindMatrices": 5}],
        "animations": [{"samplers": [{"input": 6, "output": 7}], "channels": [{"sampler": 0, "target": {"node": 0, "path": "rotation"}}]}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    (json, bin)
}

fn append_f32_attribute(json: &mut serde_json::Value, bin: &mut Vec<u8>, semantic: &str, ty: &str, values: &[f32], count: usize) {
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    let view = json["bufferViews"].as_array().unwrap().len();
    let accessor = json["accessors"].as_array().unwrap().len();
    json["bufferViews"].as_array_mut().unwrap().push(serde_json::json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
    bin.extend_from_slice(&bytes);
    bin.resize(bin.len().next_multiple_of(4), 0);
    json["accessors"].as_array_mut().unwrap().push(serde_json::json!({"bufferView": view, "componentType": 5126, "count": count, "type": ty}));
    json["meshes"][0]["primitives"][0]["attributes"][semantic] = accessor.into();
    json["buffers"][0]["byteLength"] = bin.len().into();
}

fn collected_skin_vertices(bytes: &[u8]) -> Vec<kumite_assets::SkinVertex> {
    let (doc, buffers, _) = gltf::import_slice(bytes).unwrap();
    let get = |b: gltf::Buffer| Some(&buffers.get(b.index())?.0[..]);
    let joints: Vec<usize> = doc.skins().next().unwrap().joints().map(|j| j.index()).collect();
    let mut vertices = Vec::new();
    for prim in doc.meshes().next().unwrap().primitives() {
        let r = prim.reader(get);
        let pos: Vec<[f32; 3]> = r.read_positions().unwrap().collect();
        let uv: Vec<[f32; 2]> = r.read_tex_coords(0).unwrap().into_f32().collect();
        let jo: Vec<[u16; 4]> = r.read_joints(0).unwrap().into_u16().collect();
        let we: Vec<[f32; 4]> = r.read_weights(0).unwrap().into_f32().collect();
        let nm: Vec<[f32; 3]> = r.read_normals().map(|n| n.collect()).unwrap_or_default();
        let look = |k| -> Vec<[f32; 2]> { r.read_tex_coords(k).map(|t| t.into_f32().collect()).unwrap_or_default() };
        let (l1, l2) = (look(1), look(2));
        assert!(uv.len() >= pos.len() && jo.len() >= pos.len() && we.len() >= pos.len());
        assert!(!jo.iter().flatten().any(|&j| j as usize >= joints.len()));
        for (i, (((&pos, &uv), &joints), &weights)) in pos.iter().zip(&uv).zip(&jo).zip(&we).enumerate() {
            let ([a, b], [c, d]) = (l1.get(i).copied().unwrap_or_default(), l2.get(i).copied().unwrap_or_default());
            vertices.push(kumite_assets::SkinVertex { pos, uv, joints, weights, normal: nm.get(i).copied().unwrap_or_default(), look: [a, b, c, d] });
        }
    }
    vertices
}

fn model_with_normals_and_looks() -> (serde_json::Value, Vec<u8>) {
    let (mut json, mut bin) = model();
    append_f32_attribute(&mut json, &mut bin, "NORMAL", "VEC3", &[0., 0., 1., 0., 1., 0., 1., 0., 0.], 3);
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_1", "VEC2", &[0.125, 0.25, 0.5, 0.75, 1., 0.], 3);
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_2", "VEC2", &[0.75, 0.5, 0.25, 0.125, 0.875, 1.], 3);
    (json, bin)
}

fn model_with_short_normals_and_looks() -> (serde_json::Value, Vec<u8>) {
    let (mut json, mut bin) = model();
    append_f32_attribute(&mut json, &mut bin, "NORMAL", "VEC3", &[0., 0., 1., 0., 1., 0.], 2);
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_1", "VEC2", &[0.125, 0.25, 0.5, 0.75], 2);
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_2", "VEC2", &[0.75, 0.5, 0.25, 0.125], 2);
    (json, bin)
}

#[test]
fn a_bad_glb_is_an_error_without_a_panic() {
    let (json, bin) = model();
    assert!(kumite_assets::Character::from_glb(&glb(&json, &bin)).is_ok() && kumite_assets::Stage::from_glb(&glb(&json, &bin)).is_ok(), "the model to break loads");
    // one field broken each (as fuzzing found them in converted models), and the error it gives
    let broken: [(&str, fn(&mut serde_json::Value), &str); 6] = [
        ("animation_node", |j| j["animations"][0]["channels"][0]["target"]["node"] = 1.into(), "an animation channel of the wrong kind, or of no node"),
        ("animation_path", |j| j["animations"][0]["channels"][0]["target"]["path"] = "rktation".into(), "a glb with values out of range"),
        ("image_source", |j| j["images"][0] = serde_json::json!({"mimeType": "image/png"}), "an image that is not a PNG of the glb's own, or too big"),
        ("position_accessor", |j| j["accessors"] = serde_json::json!([]), "a mesh's attribute names no accessor"),
        ("view_range", |j| j["bufferViews"][1]["byteOffset"] = 1_000_000.into(), "a buffer view outside its buffer"),
        (
            "animations_nodes",
            |j| {
                j["animations"] = vec![j["animations"][0].clone(); 2049].into();
                let mut nodes = vec![serde_json::json!({}); 2049];
                nodes[0] = j["nodes"][0].clone();
                j["nodes"] = nodes.into();
            },
            "more animations times nodes than a glb has",
        ),
    ];
    let mut bad: Vec<(String, Vec<u8>, &str)> = broken
        .iter()
        .map(|(name, f, error)| {
            let mut j = json.clone();
            f(&mut j);
            (name.to_string(), glb(&j, &bin), *error)
        })
        .collect();
    // two images each said (by the PNG's header) to be 4096×4096
    let (mut big, mut j) = (bin.clone(), json.clone());
    let at = json["bufferViews"][8]["byteOffset"].as_u64().unwrap() as usize;
    big[at + 16..at + 24].copy_from_slice(&[0, 0, 16, 0, 0, 0, 16, 0]);
    j["images"] = vec![j["images"][0].clone(); 2].into();
    bad.push(("texture_pixels".into(), glb(&j, &big), "images of more pixels together than a glb has"));
    // one big index accessor (4M, of bytes) used by three primitives: 4 MB asking for 50 MB of indices, and a
    // thousand primitives would ask for 16 GB
    let (mut big, mut j) = (bin.clone(), json.clone());
    j["bufferViews"].as_array_mut().unwrap().push(serde_json::json!({"buffer": 0, "byteOffset": big.len(), "byteLength": 1 << 22}));
    big.resize(big.len() + (1 << 22), 0);
    j["buffers"][0]["byteLength"] = big.len().into();
    j["accessors"].as_array_mut().unwrap().push(serde_json::json!({"bufferView": 9, "componentType": 5121, "count": 1 << 22, "type": "SCALAR"}));
    let mut prim = j["meshes"][0]["primitives"][0].clone();
    prim["indices"] = 8.into();
    j["meshes"][0]["primitives"] = vec![prim; 3].into();
    bad.push(("reused_accessor".into(), glb(&j, &big), "more to read than a glb has"));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bad");
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        bad.push((format!("{:?}", f.path()), std::fs::read(f.path()).unwrap(), ""));
    }
    assert!(bad.len() >= 13, "the bad files are there");
    for (name, b, error) in &bad {
        no_panic(|| {
            for e in [kumite_assets::Stage::from_glb(b).err(), kumite_assets::Character::from_glb(b).err()] {
                assert!(e.as_ref().is_some_and(|e| e.to_string().contains(error)), "{name}: {e:?}");
            }
        });
        assert!(!PANICKED.load(Ordering::SeqCst), "{name} panicked (an abort on the web)");
    }
}

#[test]
fn character_streamed_vertices_match_the_collected_reference() {
    let (missing, missing_bin) = model();
    let (present, present_bin) = model_with_normals_and_looks();
    let (short, short_bin) = model_with_short_normals_and_looks();
    for bytes in [glb(&missing, &missing_bin), glb(&present, &present_bin), glb(&short, &short_bin)] {
        let expected = collected_skin_vertices(&bytes);
        let actual = kumite_assets::Character::from_glb(&bytes).unwrap().vertices;
        assert_eq!(actual.len(), expected.len());
        for (i, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
            assert_eq!(actual.pos, expected.pos, "vertex {i} position");
            assert_eq!(actual.uv, expected.uv, "vertex {i} uv");
            assert_eq!(actual.joints, expected.joints, "vertex {i} joints");
            assert_eq!(actual.weights, expected.weights, "vertex {i} weights");
            assert_eq!(actual.normal, expected.normal, "vertex {i} normal");
            assert_eq!(actual.look, expected.look, "vertex {i} look");
        }
    }
}

#[test]
fn character_streaming_preserves_attribute_and_index_rejections() {
    for accessor in [2, 3] {
        let (mut json, bin) = model();
        json["accessors"][accessor]["count"] = 2.into();
        let error = kumite_assets::Character::from_glb(&glb(&json, &bin)).err().expect("short required stream must fail");
        assert!(error.to_string().contains("a primitive's attributes disagree"), "{error:#}");
    }

    let (json, mut bin) = model();
    let joints_at = json["bufferViews"][2]["byteOffset"].as_u64().unwrap() as usize;
    bin[joints_at..joints_at + 2].copy_from_slice(&1u16.to_le_bytes());
    let error = kumite_assets::Character::from_glb(&glb(&json, &bin)).err().expect("out-of-range joint must fail");
    assert!(error.to_string().contains("a primitive's attributes disagree"), "{error:#}");

    let (json, mut bin) = model();
    let indices_at = json["bufferViews"][4]["byteOffset"].as_u64().unwrap() as usize;
    bin[indices_at + 4..indices_at + 6].copy_from_slice(&3u16.to_le_bytes());
    let error = kumite_assets::Character::from_glb(&glb(&json, &bin)).err().expect("out-of-range index must fail");
    assert!(error.to_string().contains("an index past the vertices"), "{error:#}");
}

fn stage_base_model() -> (serde_json::Value, Vec<u8>) {
    let (mut json, bin) = model();
    json["nodes"][0]["translation"] = serde_json::json!([10.0, 0.0, 20.0]);
    (json, bin)
}

fn set_stage_image_translucent(json: &mut serde_json::Value, bin: &mut Vec<u8>) {
    // The base fixture's ninth buffer view is a 1×1 transparent PNG; replace it with a 1×1 PNG whose alpha is 128.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
        0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xd0, 0x00, 0x00, 0x04, 0x81, 0x01, 0x80, 0x2c, 0x55, 0xce, 0xb0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
        0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let view = &json["bufferViews"][8];
    let start = view["byteOffset"].as_u64().unwrap() as usize;
    let old_len = view["byteLength"].as_u64().unwrap() as usize;
    bin.splice(start..start + old_len, PNG.iter().copied());
    bin.truncate(start + PNG.len());
    bin.resize(bin.len().next_multiple_of(4), 0);
    json["bufferViews"][8]["byteLength"] = PNG.len().into();
    json["buffers"][0]["byteLength"] = bin.len().into();
}

fn stage_with_all_attributes(color_tail_alpha: f32, cell_tail_count: f32, translucent_texture: bool) -> Vec<u8> {
    let (mut json, mut bin) = stage_base_model();
    if translucent_texture {
        set_stage_image_translucent(&mut json, &mut bin);
    }
    append_f32_attribute(&mut json, &mut bin, "COLOR_0", "VEC4", &[0.1, 0.2, 0.3, 1., 0.4, 0.5, 0.6, 1., 0.7, 0.8, 0.9, 1., 0.4, 0.3, 0.2, color_tail_alpha], 4);
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_1", "VEC2", &[-2., 3., 4., 5., 6., 7., 8., 9.], 4);
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_2", "VEC2", &[1., 0., 2., 0., 3., 0., 4., cell_tail_count], 4);
    append_f32_attribute(&mut json, &mut bin, "NORMAL", "VEC3", &[1., 0., 0., 0., 1., 0., 0., 0., 1., 0., -1., 0.], 4);
    json["materials"][0]["alphaMode"] = "BLEND".into();
    json["materials"][0]["extras"] = serde_json::json!({"env": 2.0, "fog": 1.0, "gs_alpha": 1.0});
    glb(&json, &bin)
}

fn stage_with_missing_optionals_and_translucent_texture() -> Vec<u8> {
    let (mut json, mut bin) = stage_base_model();
    set_stage_image_translucent(&mut json, &mut bin);
    json["materials"][0]["alphaMode"] = "BLEND".into();
    json["materials"][0]["extras"] = serde_json::json!({"env": 2.0, "fog": 1.0, "gs_alpha": 1.0});
    glb(&json, &bin)
}

fn stage_with_inactive_short_optionals() -> Vec<u8> {
    let (mut json, mut bin) = stage_base_model();
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_1", "VEC2", &[9., 8.], 1);
    append_f32_attribute(&mut json, &mut bin, "NORMAL", "VEC3", &[1., 0., 0.], 1);
    glb(&json, &bin)
}

fn collected_stage_primitive(bytes: &[u8]) -> (Vec<kumite_assets::Vertex>, Vec<u32>, u8) {
    let (doc, buffers, images) = gltf::import_slice(bytes).unwrap();
    let get = |b: gltf::Buffer| Some(&buffers.get(b.index())?.0[..]);
    let node = doc.scenes().next().unwrap().nodes().next().unwrap();
    let xf = glam::Mat4::IDENTITY * glam::Mat4::from_cols_array_2d(&node.transform().matrix());
    let see_through: Vec<bool> = images
        .iter()
        .map(|image| {
            let (mut all, mut part) = (0usize, 0usize);
            let mut observe = |alpha: u8| {
                if alpha > 16 {
                    all += 1;
                    part += usize::from(alpha < 240);
                }
            };
            match image.format {
                gltf::image::Format::R8G8B8A8 => image.pixels.as_chunks::<4>().0.iter().for_each(|p| observe(p[3])),
                gltf::image::Format::R8G8B8 => image.pixels.as_chunks::<3>().0.iter().for_each(|_| observe(255)),
                _ => {}
            }
            part * 2 > all
        })
        .collect();
    let prim = doc.meshes().next().unwrap().primitives().next().unwrap();
    let r = prim.reader(get);
    let pos: Vec<[f32; 3]> = r.read_positions().unwrap().collect();
    let uv: Vec<[f32; 2]> = r.read_tex_coords(0).unwrap().into_f32().collect();
    let col: Vec<[f32; 4]> = match r.read_colors(0) {
        Some(c) => c.into_rgba_f32().collect(),
        None => vec![[1.0; 4]; pos.len()],
    };
    assert!(uv.len() >= pos.len() && col.len() >= pos.len());
    let cells: Vec<[f32; 4]> = match (r.read_tex_coords(1), r.read_tex_coords(2)) {
        (Some(c), Some(l)) => c
            .into_f32()
            .zip(l.into_f32())
            .map(|([x, z], [level, count])| {
                let center = xf.transform_point3(glam::Vec3::new(x, 0.0, z));
                [center.x, center.z, level, count]
            })
            .collect(),
        _ => vec![[0.0; 4]; pos.len()],
    };
    assert!(cells.len() >= pos.len());
    let extras = prim.material().extras().as_ref().and_then(|x| serde_json::from_str::<serde_json::Value>(x.get()).ok()).unwrap_or_default();
    let env = extras["env"].as_f64().unwrap_or(0.0) as f32;
    let w = env + if extras["fog"].as_f64().is_some_and(|f| f > 0.0) { 16.0 } else { 0.0 };
    let gs_alpha = if extras["gs_alpha"].as_f64().is_some_and(|f| f > 0.0) { 255.0 / 128.0 } else { 1.0 };
    let normals: Vec<[f32; 4]> = match r.read_normals().filter(|_| env > 0.0) {
        Some(n) => n.map(|n| [n[0], n[1], n[2], w]).collect(),
        None => vec![[0.0, 0.0, 0.0, w]; pos.len()],
    };
    assert!(normals.len() >= pos.len());
    let vertices = pos
        .iter()
        .zip(&uv)
        .zip(&col)
        .zip(&cells)
        .zip(&normals)
        .map(|((((&p, &uv), &[r, g, b, a]), &cell), &normal)| kumite_assets::Vertex { pos: xf.transform_point3(glam::Vec3::from(p)).to_array(), uv, color: [r, g, b, a * gs_alpha], cell, normal })
        .collect();
    let indices: Vec<u32> = r.read_indices().unwrap().into_u32().collect();
    assert!(!indices.iter().any(|&i| i as usize >= pos.len()));
    let texture = prim.material().pbr_metallic_roughness().base_color_texture().map_or(0, |t| t.texture().source().index());
    let blend = match prim.material().name() {
        Some("additive") => 1,
        Some("shade") => 2,
        Some("previous_frame") => 5,
        None if prim.material().alpha_mode() == gltf::material::AlphaMode::Blend && col.iter().any(|c| c[3] < 1.0) => 3,
        None if prim.material().alpha_mode() == gltf::material::AlphaMode::Blend && see_through.get(texture) == Some(&true) && cells.iter().all(|c| c[3] == 0.0) => 3,
        None if prim.material().alpha_mode() == gltf::material::AlphaMode::Blend && cells.iter().any(|c| c[3] > 0.0) => 4,
        _ => 0,
    };
    (vertices, indices, blend)
}

#[test]
fn stage_streamed_attributes_match_the_old_collector_and_all_consumers() {
    let (missing, missing_bin) = stage_base_model();
    let cases = [
        (glb(&missing, &missing_bin), 0),
        (stage_with_inactive_short_optionals(), 0),
        (stage_with_missing_optionals_and_translucent_texture(), 3),
        (stage_with_all_attributes(1.0, 1.0, false), 4),
        (stage_with_all_attributes(0.5, 0.0, false), 3),
        (stage_with_all_attributes(1.0, 1.0, true), 4),
    ];
    for (bytes, expected_blend) in cases {
        let (expected_vertices, expected_indices, old_blend) = collected_stage_primitive(&bytes);
        let stage = kumite_assets::Stage::from_glb(&bytes).unwrap();
        assert_eq!(stage.meshes.len(), 1);
        let mesh = &stage.meshes[0];
        assert_eq!(mesh.indices, expected_indices);
        assert_eq!(mesh.blend, old_blend);
        assert_eq!(mesh.blend, expected_blend);
        assert_eq!(mesh.texture, 0);
        assert!(mesh.motion.is_none());
        assert_eq!(mesh.vertices.len(), expected_vertices.len());
        for (i, (actual, expected)) in mesh.vertices.iter().zip(&expected_vertices).enumerate() {
            assert_eq!(actual.pos, expected.pos, "vertex {i} position");
            assert_eq!(actual.uv, expected.uv, "vertex {i} uv");
            assert_eq!(actual.color, expected.color, "vertex {i} color");
            assert_eq!(actual.cell, expected.cell, "vertex {i} cell");
            assert_eq!(actual.normal, expected.normal, "vertex {i} normal");
        }
    }
}

#[test]
fn stage_streaming_preserves_short_attribute_and_index_errors() {
    let mut bad = Vec::new();
    let (mut json, bin) = stage_base_model();
    json["accessors"][1]["count"] = 2.into();
    bad.push(glb(&json, &bin));

    let (mut json, mut bin) = stage_base_model();
    append_f32_attribute(&mut json, &mut bin, "COLOR_0", "VEC4", &[1., 1., 1., 1., 0., 0., 0., 1.], 2);
    bad.push(glb(&json, &bin));

    let (mut json, mut bin) = stage_base_model();
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_1", "VEC2", &[0., 0., 1., 1.], 2);
    append_f32_attribute(&mut json, &mut bin, "TEXCOORD_2", "VEC2", &[0., 0., 1., 1.], 2);
    bad.push(glb(&json, &bin));

    let (mut json, mut bin) = stage_base_model();
    append_f32_attribute(&mut json, &mut bin, "NORMAL", "VEC3", &[1., 0., 0., 0., 1., 0.], 2);
    json["materials"][0]["extras"] = serde_json::json!({"env": 1.0});
    bad.push(glb(&json, &bin));

    for bytes in bad {
        let error = kumite_assets::Stage::from_glb(&bytes).err().expect("short active attribute must fail");
        assert!(error.to_string().contains("a primitive's attributes disagree"), "{error:#}");
    }

    let (json, mut bin) = stage_base_model();
    let indices_at = json["bufferViews"][4]["byteOffset"].as_u64().unwrap() as usize;
    bin[indices_at + 4..indices_at + 6].copy_from_slice(&3u16.to_le_bytes());
    let error = kumite_assets::Stage::from_glb(&glb(&json, &bin)).err().expect("out-of-range index must fail");
    assert!(error.to_string().contains("an index past the vertices"), "{error:#}");
}

fn append_scalar_accessor(json: &mut serde_json::Value, bin: &mut Vec<u8>, component_type: u32, bytes: &[u8], count: usize) -> usize {
    let view = json["bufferViews"].as_array().unwrap().len();
    let accessor = json["accessors"].as_array().unwrap().len();
    json["bufferViews"].as_array_mut().unwrap().push(serde_json::json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
    bin.extend_from_slice(bytes);
    bin.resize(bin.len().next_multiple_of(4), 0);
    json["accessors"].as_array_mut().unwrap().push(serde_json::json!({"bufferView": view, "componentType": component_type, "count": count, "type": "SCALAR"}));
    json["buffers"][0]["byteLength"] = bin.len().into();
    accessor
}

fn collected_animation_extras(bytes: &[u8]) -> (Vec<[u16; 57]>, Vec<[i16; 49]>) {
    let (doc, buffers, _) = gltf::import_slice(bytes).unwrap();
    let get = |b: gltf::Buffer| Some(&buffers.get(b.index())?.0[..]);
    let animation = doc.animations().next().unwrap();
    let extras = animation.extras().as_ref().and_then(|x| serde_json::from_str::<serde_json::Value>(x.get()).ok()).unwrap_or_default();
    let angles = extras["angles"]
        .as_u64()
        .and_then(|i| doc.accessors().nth(i as usize))
        .filter(|a| a.data_type() == gltf::accessor::DataType::U16 && a.dimensions() == gltf::accessor::Dimensions::Scalar)
        .map(|a| {
            let v: Vec<u16> = gltf::accessor::Iter::<u16>::new(a, get).map(Iterator::collect).unwrap_or_default();
            v.as_chunks::<57>().0.to_vec()
        })
        .unwrap_or_default();
    let channels = extras["channels"]
        .as_u64()
        .and_then(|i| doc.accessors().nth(i as usize))
        .filter(|a| a.data_type() == gltf::accessor::DataType::I16 && a.dimensions() == gltf::accessor::Dimensions::Scalar)
        .map(|a| {
            let v: Vec<i16> = gltf::accessor::Iter::<i16>::new(a, get).map(Iterator::collect).unwrap_or_default();
            v.as_chunks::<49>().0.to_vec()
        })
        .unwrap_or_default();
    (angles, channels)
}

#[test]
fn animation_extras_streaming_matches_the_old_flat_collector() {
    let (plain, plain_bin) = model();
    let mut wrong_type = plain.clone();
    wrong_type["animations"][0]["extras"] = serde_json::json!({"angles": 0, "channels": 1});
    let mut missing_accessor = plain.clone();
    missing_accessor["animations"][0]["extras"] = serde_json::json!({"angles": 9999, "channels": 9999});

    let (mut populated, mut populated_bin) = model();
    let angle_values: Vec<u16> = (0..(57 * 2 + 13)).map(|i| ((i * 257 + 3) % 65536) as u16).collect();
    let channel_values: Vec<i16> = (0..(49 * 3 + 8)).map(|i| i as i16 * 31 - 1200).collect();
    let angle_bytes: Vec<u8> = angle_values.iter().flat_map(|v| v.to_le_bytes()).collect();
    let channel_bytes: Vec<u8> = channel_values.iter().flat_map(|v| v.to_le_bytes()).collect();
    let angle_accessor = append_scalar_accessor(&mut populated, &mut populated_bin, 5123, &angle_bytes, angle_values.len());
    let channel_accessor = append_scalar_accessor(&mut populated, &mut populated_bin, 5122, &channel_bytes, channel_values.len());
    populated["animations"][0]["extras"] = serde_json::json!({"angles": angle_accessor, "channels": channel_accessor});

    let cases = [glb(&plain, &plain_bin), glb(&wrong_type, &plain_bin), glb(&missing_accessor, &plain_bin), glb(&populated, &populated_bin)];
    for bytes in cases {
        let (expected_angles, expected_channels) = collected_animation_extras(&bytes);
        let actual = kumite_assets::Character::from_glb(&bytes).unwrap();
        let clip = actual.clips.first().unwrap();
        assert_eq!(clip.angles, expected_angles);
        assert_eq!(clip.channels, expected_channels);

        let mut recipient = kumite_assets::Character::from_glb(&glb(&plain, &plain_bin)).unwrap();
        recipient.add_motions(&bytes).unwrap();
        let motion_clip = recipient.clips.last().unwrap();
        assert_eq!(motion_clip.angles, expected_angles);
        assert_eq!(motion_clip.channels, expected_channels);
    }
}

/// Every converted model passes the checks (they refuse what the converter never writes, nothing it does).
#[test]
fn every_converted_glb_loads() {
    let root = std::env::var_os("OPENKUMITE_ASSETS").map_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"), std::path::PathBuf::from);
    let glbs = |dir: &str| -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "glb")).collect();
        v.sort();
        v
    };
    for p in glbs("stages") {
        if let Err(e) = kumite_assets::Stage::load(&p) {
            panic!("{}: {e:#}", p.display());
        }
    }
    for p in glbs("characters") {
        if let Err(e) = kumite_assets::Character::load(&p) {
            panic!("{}: {e:#}", p.display());
        }
    }
}

/// A stage object's keys go round: the last key is where the first one's motion goes on, never shown.
#[test]
fn joint_keys_go_round() {
    use glam::{Quat, Vec3};
    let j = kumite_assets::Joint { rest: (Vec3::ZERO, Quat::IDENTITY, Vec3::ONE), translations: (0..4).map(|k| Vec3::X * k as f32).collect(), rotations: vec![], face: false, name: String::new() };
    let x = |f| j.at(f).w_axis.x;
    assert_eq!([x(0), x(1), x(2), x(3), x(4)], [0.0, 1.0, 2.0, 0.0, 1.0]);
    let parent = kumite_assets::Joint { rest: (Vec3::Y, Quat::IDENTITY, Vec3::splat(2.0)), ..Default::default() };
    let m = kumite_assets::Joint::chain(&[parent.clone(), j], 1, glam::Mat4::IDENTITY, Vec3::ZERO);
    assert_eq!(m.transform_point3(Vec3::ZERO), Vec3::new(2.0, 1.0, 0.0));
    // a joint that faces the eye turns its +z towards it (here: the eye along +x)
    let lamp = kumite_assets::Joint { rest: (Vec3::ZERO, Quat::IDENTITY, Vec3::ONE), face: true, ..Default::default() };
    let m = kumite_assets::Joint::chain(&[parent, lamp], 0, glam::Mat4::IDENTITY, Vec3::new(10.0, 1.0, 0.0));
    assert!((m.transform_vector3(Vec3::Z).normalize() - Vec3::X).length() < 1e-5);
}
