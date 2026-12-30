// Wavefront OBJ mesh importer.
//
// Parses vertex positions, optional normals, and triangle/quad faces.
// Quads are split into two triangles.
// Only the first object/group is imported (no multi-object support needed).

use crate::scene::model::mesh_model::MeshModel;

/// Map an OBJ vertex number to a zero-based index: positive numbers count from
/// 1, negative ones back from the end. `None` when it names no vertex.
fn resolve_index(raw: i64, len: usize) -> Option<usize> {
    let index = if raw < 0 { len as i64 + raw } else { raw - 1 };
    usize::try_from(index).ok().filter(|&i| i < len)
}

/// Parse OBJ text into a MeshModel.
///
/// A file that cannot be imported whole is refused with the reason: a vertex
/// that is not three finite numbers, a face that names a missing or invalid
/// vertex, or no geometry at all. Nothing is dropped silently.
pub fn parse_obj(src: &str, color: [f32; 4]) -> Result<MeshModel, String> {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals_raw: Vec<[f32; 3]> = Vec::new();
    // Each face vertex: (pos_idx, normal_idx_opt)
    let mut face_verts: Vec<(usize, Option<usize>)> = Vec::new();
    let mut bad_faces = 0usize;

    for (line_no, line) in src.lines().enumerate() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }

        let mut parts = line.split_whitespace();
        let keyword = parts.next().unwrap_or("");

        match keyword {
            "v" => {
                let vals: Option<Vec<f32>> = parts.map(|s| s.parse::<f32>().ok()).collect();
                match vals {
                    Some(vals) if vals.len() >= 3 && vals[..3].iter().all(|v| v.is_finite()) => {
                        // OBJ is Y-up right-handed; OpenCADStudio's world is Z-up.
                        // Rotate +90° about X so OBJ Y→world Z (up): (x, y, z) → (x, -z, y).
                        positions.push([vals[0], -vals[2], vals[1]]);
                    }
                    _ => {
                        return Err(format!(
                            "line {}: a vertex must be three finite numbers",
                            line_no + 1
                        ));
                    }
                }
            }
            "vn" => {
                let vals: Vec<f32> = parts.filter_map(|s| s.parse().ok()).collect();
                if vals.len() >= 3 {
                    normals_raw.push([vals[0], -vals[2], vals[1]]);
                }
            }
            "f" => {
                // Collect vertex descriptors "v", "v/vt", "v/vt/vn", "v//vn". A
                // corner that names no vertex makes the whole face invalid.
                let mut descs: Vec<(usize, Option<usize>)> = Vec::new();
                let mut valid = true;
                for token in parts {
                    let mut it = token.split('/');
                    let pos = it
                        .next()
                        .and_then(|s| s.parse::<i64>().ok())
                        .and_then(|raw| resolve_index(raw, positions.len()));
                    let Some(pos) = pos else {
                        valid = false;
                        break;
                    };
                    it.next(); // skip vt
                    // A normal index that names nothing leaves that corner to
                    // its face normal, as a missing one does.
                    let norm = it
                        .next()
                        .and_then(|s| s.parse::<i64>().ok())
                        .and_then(|raw| resolve_index(raw, normals_raw.len()));
                    descs.push((pos, norm));
                }
                if !valid || descs.len() < 3 {
                    bad_faces += 1;
                    continue;
                }
                // A fan is only right for convex faces; floor-plan n-gons
                // are concave, so larger faces go through the kernel's
                // triangulator and fall back to the fan if it declines. (#680)
                let corners: Vec<[f64; 3]> = descs
                    .iter()
                    .map(|(pos_i, _)| {
                        let p = positions.get(*pos_i).copied().unwrap_or([0.0; 3]);
                        [p[0] as f64, p[1] as f64, p[2] as f64]
                    })
                    .collect();
                let triangles = if descs.len() > 3 {
                    crate::entities::mesh::triangulate_planar_indices(&corners)
                } else {
                    Vec::new()
                };
                if triangles.is_empty() {
                    for k in 1..(descs.len() as isize - 1) {
                        face_verts.push(descs[0]);
                        face_verts.push(descs[k as usize]);
                        face_verts.push(descs[k as usize + 1]);
                    }
                } else {
                    for triangle in triangles {
                        face_verts.extend(triangle.map(|index| descs[index]));
                    }
                }
            }
            _ => {}
        }
    }

    if bad_faces > 0 {
        return Err(format!(
            "{bad_faces} face(s) name a vertex that does not exist; the file was not imported"
        ));
    }
    if positions.is_empty() || face_verts.is_empty() {
        return Err("no usable geometry in file".to_string());
    }

    // Build flat (un-indexed) vertex + normal arrays.
    let mut verts: Vec<[f32; 3]> = Vec::with_capacity(face_verts.len());
    let mut norms: Vec<[f32; 3]> = Vec::with_capacity(face_verts.len());
    let mut indices: Vec<u32> = Vec::with_capacity(face_verts.len());
    let mut has_normal: Vec<bool> = Vec::with_capacity(face_verts.len());

    for (vi, (pos_i, norm_i)) in face_verts.iter().enumerate() {
        let pos = *positions.get(*pos_i).unwrap_or(&[0.0; 3]);
        verts.push(pos);
        let norm = norm_i
            .and_then(|ni| normals_raw.get(ni).copied())
            .filter(|n| {
                n.iter().all(|value| value.is_finite())
                    && n.iter().map(|value| value * value).sum::<f32>() > 1e-12
            });
        has_normal.push(norm.is_some());
        norms.push(norm.unwrap_or([0.0, 0.0, 0.0]));
        indices.push(vi as u32);
    }

    // A vertex the file gives no usable normal (the file lists none, the face
    // omits its normal indices, or an index is out of range) takes its face
    // normal instead of staying zero.
    for tri in indices.chunks_exact(3) {
        if tri.iter().all(|&v| has_normal[v as usize]) {
            continue;
        }
        let a = verts[tri[0] as usize];
        let b = verts[tri[1] as usize];
        let c = verts[tri[2] as usize];
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nx = ab[1] * ac[2] - ab[2] * ac[1];
        let ny = ab[2] * ac[0] - ab[0] * ac[2];
        let nz = ab[0] * ac[1] - ab[1] * ac[0];
        let len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-12);
        let n = [nx / len, ny / len, nz / len];
        for &v in tri {
            if !has_normal[v as usize] {
                norms[v as usize] = n;
            }
        }
    }

    Ok(MeshModel {
        name: String::new(),
        verts,
        verts_low: Vec::new(),
        normals: norms,
        indices,
        triangle_material_handles: Vec::new(),
        triangle_colors: Vec::new(),
        color,
        selected: false,
    })
}

#[cfg(test)]
mod tests {
    use super::parse_obj;

    const COLOR: [f32; 4] = [0.7, 0.7, 0.85, 1.0];

    /// A unit square in the OBJ ground plane (Y-up), so it lands in world XY
    /// with its counter-clockwise faces pointing up +Z.
    const SQUARE: &str = "v 0 0 0\nv 1 0 0\nv 1 0 -1\nv 0 0 -1\n";

    fn assert_normals(normals: &[[f32; 3]], expected: [f32; 3]) {
        for (i, n) in normals.iter().enumerate() {
            let close = n.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-6);
            assert!(close, "vertex {i}: expected normal {expected:?}, got {n:?}");
        }
    }

    /// OBJ lets a face omit normal indices even when the file lists normals.
    /// That face used to get a zero normal instead of its face normal.
    #[test]
    fn a_face_without_normal_indices_gets_its_face_normal() {
        let src = format!("{SQUARE}vn 0 1 0\nf 1//1 2//1 3//1\nf 1 3 4\n");
        let mesh = parse_obj(&src, COLOR).expect("mesh");
        assert_eq!(mesh.normals.len(), 6);
        assert_normals(&mesh.normals[3..], [0.0, 0.0, 1.0]);
    }

    /// A normal index past the end of the list is treated like a missing one.
    #[test]
    fn an_out_of_range_normal_index_gets_the_face_normal() {
        let src = format!("{SQUARE}vn 0 1 0\nf 1//7 2//7 3//7\n");
        let mesh = parse_obj(&src, COLOR).expect("mesh");
        assert_normals(&mesh.normals, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_zero_normal_gets_the_face_normal() {
        let src = format!("{SQUARE}vn 0 0 0\nf 1//1 2//1 3//1\n");
        let mesh = parse_obj(&src, COLOR).expect("mesh");
        assert_normals(&mesh.normals, [0.0, 0.0, 1.0]);
    }

    /// Only the vertex with a bad index is filled; its neighbours keep theirs.
    #[test]
    fn only_the_vertex_without_a_normal_is_filled() {
        let src = format!("{SQUARE}vn 1 0 0\nf 1//1 2//9 3//1\n");
        let mesh = parse_obj(&src, COLOR).expect("mesh");
        assert_normals(&mesh.normals[0..1], [1.0, 0.0, 0.0]);
        assert_normals(&mesh.normals[1..2], [0.0, 0.0, 1.0]);
        assert_normals(&mesh.normals[2..3], [1.0, 0.0, 0.0]);
    }

    /// Normals the file supplies are kept as written (converted to Z-up).
    #[test]
    fn supplied_normals_are_kept() {
        let src = format!("{SQUARE}vn 1 0 0\nf 1//1 2//1 3//1\nf 1//1 3//1 4//1\n");
        let mesh = parse_obj(&src, COLOR).expect("mesh");
        assert_normals(&mesh.normals, [1.0, 0.0, 0.0]);
    }

    /// A file without any normals still gets face normals.
    #[test]
    fn a_file_without_normals_gets_face_normals() {
        let src = format!("{SQUARE}f 1 2 3 4\n");
        let mesh = parse_obj(&src, COLOR).expect("mesh");
        assert_eq!(mesh.normals.len(), 6);
        assert_normals(&mesh.normals, [0.0, 0.0, 1.0]);
    }

    /// A face naming a vertex past the end is refused, not drawn to the origin.
    #[test]
    fn a_face_naming_a_missing_vertex_refuses_the_file() {
        let err = parse_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 9\n", COLOR).unwrap_err();
        assert!(err.contains("1 face"), "{err}");
    }

    /// OBJ numbers vertices from 1, so index 0 names nothing.
    #[test]
    fn a_face_with_index_zero_refuses_the_file() {
        let err = parse_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 0 1 2\n", COLOR).unwrap_err();
        assert!(err.contains("1 face"), "{err}");
    }

    /// A non-finite coordinate is refused rather than becoming a NaN bounding box.
    #[test]
    fn a_non_finite_vertex_refuses_the_file() {
        let err = parse_obj("v nan 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n", COLOR).unwrap_err();
        assert!(err.contains("vertex"), "{err}");
        assert!(parse_obj("v 0 0 0\nv inf 0 0\nv 0 1 0\nf 1 2 3\n", COLOR).is_err());
    }

    /// Negative indices count back from the last vertex defined so far.
    #[test]
    fn negative_indices_count_back_from_the_last_vertex() {
        let mesh = parse_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\n", COLOR).expect("mesh");
        assert_eq!(mesh.indices.len(), 3);
    }
}
