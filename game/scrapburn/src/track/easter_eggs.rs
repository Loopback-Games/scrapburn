//! Little tributes mounted on the approach face of each circuit's sector landmarks.

use std::f32::consts::{PI, TAU};

use glam::{Mat4, Quat, Vec3, vec3};
use rivet_render::{EMISSIVE, MeshData, UNTEXTURED, material};

use super::{Layer, TrackId, quad, textured_box};

/// Rows of paint or light on the prop. Merge adjacent pixels of a color into one quad.
fn stencil(mesh: &mut MeshData, face: Mat4, rows: &[&str], pixel: f32, inks: &[[f32; 3]]) {
    for (y, row) in rows.iter().enumerate() {
        let top = (rows.len() as f32 * 0.5 - y as f32) * pixel;
        let mut x = -(row.len() as f32) * 0.5 * pixel;
        for run in row.as_bytes().chunk_by(|a, b| a == b) {
            let end = x + run.len() as f32 * pixel;
            if run[0] != b'.' {
                let [r, g, b] = inks[if run[0] == b'#' {
                    0
                } else {
                    (run[0] - b'0') as usize
                }];
                let p = |x, y| face.transform_point3(vec3(x, y, 0.));
                quad(
                    mesh,
                    [
                        p(x, top - pixel),
                        p(end, top - pixel),
                        p(end, top),
                        p(x, top),
                    ],
                    [[0.; 2]; 4],
                    [r * 0.63, g * 0.63, b * 0.63, 0.],
                    material(0, 0, UNTEXTURED | EMISSIVE),
                );
            }
            x = end;
        }
    }
}

pub(super) fn decorate(mesh: &mut MeshData, id: TrackId, sector: Mat4) {
    let face = |x, y, z| sector * Mat4::from_translation(vec3(x, y, z)) * Mat4::from_rotation_y(PI);
    match id {
        TrackId::Dustbowl => {
            // Crash Bandicoot's TNT crate, stashed on the scrap catwalk.
            let crate_frame = face(4., 10.32, -1.5);
            textured_box(
                mesh,
                Vec3::splat(1.48),
                crate_frame,
                Layer::WoodPlanks,
                [0.94, 0.12, 0.07],
            );
            for y in [-1.21, 1.21] {
                textured_box(
                    mesh,
                    vec3(1.52, 0.18, 1.52),
                    crate_frame * Mat4::from_translation(Vec3::Y * y),
                    Layer::WoodPlanks,
                    [1., 0.68, 0.16],
                );
            }
            stencil(
                mesh,
                crate_frame * Mat4::from_translation(Vec3::Z * 1.49),
                &[
                    "000.0..0.000",
                    ".0..00.0..0.",
                    ".0..0.00..0.",
                    ".0..0..0..0.",
                    ".0..0..0..0.",
                ],
                0.22,
                &[[1., 0.78, 0.19]],
            );
        }
        TrackId::Grindstone => {
            // Zelda's three golden triangles, embroidered on the peacock standard.
            stencil(
                mesh,
                face(-9.6, 8.9, -2.43),
                &[
                    ".....00.....",
                    "....0000....",
                    "...000000...",
                    "..00....00..",
                    ".0000..0000.",
                    "000000000000",
                ],
                0.20,
                &[[0.98, 0.72, 0.16]],
            );
        }
        TrackId::Skyway => {
            // The Tony Hawk secret tape, balanced on the end of a neon arch.
            let tape = face(4.55, 10.97, -2.) * Mat4::from_rotation_z(-0.14);
            textured_box(
                mesh,
                vec3(1.72, 0.96, 0.28),
                tape,
                Layer::TechPanel,
                [0.19, 0.17, 0.23],
            );
            stencil(
                mesh,
                tape * Mat4::from_translation(Vec3::Z * 0.29),
                &[
                    "111111111111111",
                    "100000000000001",
                    "..222.....222..",
                    ".22022...22022.",
                    "..222.....222..",
                    "...............",
                    "...111111111...",
                ],
                0.20,
                &[[0.16, 0.12, 0.22], [0.93, 0.37, 0.64], [0.82, 0.83, 0.72]],
            );
        }
        TrackId::Orchard => {
            // A Pikmin pellet posy peeking out from the crystal roots.
            let flower = face(-11.5, 5.9, -2.6);
            textured_box(
                mesh,
                vec3(0.14, 4.4, 0.14),
                flower * Mat4::from_translation(-Vec3::Y * 4.4),
                Layer::WoodPlanks,
                [0.24, 0.64, 0.24],
            );
            stencil(
                mesh,
                flower,
                &[
                    ".....000.....",
                    "..00.000.00..",
                    ".00011111000.",
                    ".00112211100.",
                    "...1112111...",
                    "0011112111100",
                    "0011112111100",
                    "...1122211...",
                    ".00111111100.",
                    ".00011111000.",
                    "..00.000.00..",
                    ".....000.....",
                ],
                0.36,
                &[[0.94, 0.85, 0.62], [0.78, 0.11, 0.10], [1., 0.95, 0.71]],
            );
        }
        TrackId::Helios => ringworld(mesh, face(10.1, 8.8, -1.5)),
    }
}

/// A cutaway model of Halo's Installation 04 on the transit dial. The landscape runs
/// around the inner circumference of the metal band.
fn ringworld(mesh: &mut MeshData, mount: Mat4) {
    let frame = mount * Mat4::from_rotation_z(-0.55) * Mat4::from_rotation_x(0.95);
    let point = |i: usize, radius, z| {
        let angle = TAU * i as f32 / 40.;
        frame.transform_point3(vec3(radius * angle.cos(), radius * angle.sin(), z))
    };
    let metal = [0.62, 0.69, 0.75, 0.];
    for i in 0..40 {
        let j = i + 1;
        let land = if matches!(i % 17, 2..=6 | 10..=11) {
            [0.30, 0.68, 0.31, 0.]
        } else {
            [0.15, 0.55, 0.83, 0.]
        };
        for (v, tint) in [
            (
                [
                    point(i, 2.7, -0.53),
                    point(j, 2.7, -0.53),
                    point(j, 2.7, 0.53),
                    point(i, 2.7, 0.53),
                ],
                metal,
            ),
            (
                [
                    point(i, 2.5, 0.53),
                    point(j, 2.5, 0.53),
                    point(j, 2.5, -0.53),
                    point(i, 2.5, -0.53),
                ],
                land,
            ),
            (
                [
                    point(i, 2.7, 0.53),
                    point(j, 2.7, 0.53),
                    point(j, 2.5, 0.53),
                    point(i, 2.5, 0.53),
                ],
                metal,
            ),
            (
                [
                    point(i, 2.5, -0.53),
                    point(j, 2.5, -0.53),
                    point(j, 2.7, -0.53),
                    point(i, 2.7, -0.53),
                ],
                metal,
            ),
        ] {
            quad(mesh, v, [[0.; 2]; 4], tint, material(0, 0, UNTEXTURED));
        }
    }
}

pub(super) fn second_landmark(mesh: &mut MeshData, id: TrackId, sector: Mat4) {
    let face = |x, y, z| sector * Mat4::from_translation(vec3(x, y, z)) * Mat4::from_rotation_y(PI);
    match id {
        TrackId::Dustbowl => {
            // A battered red crowbar hanging from the next truss by its hook.
            let mount = face(-6., 8.4, -1.85);
            for (a, b, r, color) in [
                ((1.2, 0.1), (1., 0.58), 0.12, [0.65, 0.63, 0.55]),
                ((1., 0.58), (0.57, 0.63), 0.13, [0.76, 0.14, 0.08]),
                ((0.57, 0.63), (-1.25, -2.2), 0.13, [0.90, 0.15, 0.07]),
                ((-1.25, -2.2), (-1.65, -2.45), 0.11, [0.65, 0.63, 0.55]),
            ] {
                let (a, b) = (vec3(a.0, a.1, 0.), vec3(b.0, b.1, 0.));
                let span = b - a;
                let xf = Mat4::from_rotation_translation(
                    Quat::from_rotation_arc(Vec3::Y, span.normalize()),
                    (a + b) * 0.5,
                );
                textured_box(
                    mesh,
                    vec3(r, span.length() * 0.5, r),
                    mount * xf,
                    Layer::MetalRust,
                    color,
                );
            }
        }
        TrackId::Grindstone => {
            // Rival guilds rented the arch. One sells lumber, the other converts customers.
            for (x, headline, trade, ink) in [
                (4.3, "ZUG ZUG", "LUMBER CO.", [0.60, 0.98, 0.39]),
                (-4.3, "WOLOLO", "CHOIR SCHOOL", [0.55, 0.79, 1.]),
            ] {
                let board = face(x, 10.4, -1.85);
                textured_box(
                    mesh,
                    vec3(3.65, 1.04, 0.15),
                    board,
                    Layer::WoodPlanks,
                    [0.34, 0.24, 0.17],
                );
                for (line, pixel, y) in [(headline, 0.14, 0.39), (trade, 0.09, -0.52)] {
                    let width = line.len() as f32;
                    for (i, ch) in line.chars().enumerate() {
                        if let Some(glyph) = crate::posters::glyph(ch) {
                            let x = (i as f32 - (width - 1.) * 0.5) * 6. * pixel;
                            stencil(
                                mesh,
                                board * Mat4::from_translation(vec3(x, y, 0.17)),
                                &glyph,
                                pixel,
                                &[ink],
                            );
                        }
                    }
                }
            }
        }
        TrackId::Skyway => {
            // A Lemmings builder has almost bridged the gap between the arch tips.
            let stairs = face(-4.5, 10., -2.);
            for i in 0..7 {
                textured_box(
                    mesh,
                    vec3(0.48, 0.10, 0.40),
                    stairs * Mat4::from_translation(vec3(-0.52 * i as f32, i as f32 * 0.20, 0.)),
                    Layer::WoodPlanks,
                    [0.92, 0.55, 0.25],
                );
            }
            stencil(
                mesh,
                stairs * Mat4::from_translation(vec3(-3.1, 2.38, 0.)),
                &[
                    ".0000..", "000000.", "..1110.", "..111..", "..2221.", ".2222..", ".2222..",
                    ".11.11.",
                ],
                0.27,
                &[[0.30, 0.96, 0.10], [0.99, 0.78, 0.50], [0.12, 0.28, 0.88]],
            );
        }
        TrackId::Orchard => warp_pipe(mesh, face(10.2, 3.8, -3.0)),
        TrackId::Helios => {
            // Worms Armageddon's Super Sheep cuts across the observatory airspace.
            stencil(
                mesh,
                face(-7.3, 9.3, -2.2) * Mat4::from_rotation_z(0.15),
                &[
                    "...............22.",
                    "....3333.....2222.",
                    "33333333111112242.",
                    "..3333111111122222",
                    "....3111111111222.",
                    "....1111111111....",
                    ".....11111111.....",
                    "......22..22......",
                ],
                0.35,
                &[
                    [0.; 3],
                    [0.98, 0.95, 0.79],
                    [0.23, 0.18, 0.26],
                    [0.94, 0.12, 0.12],
                    [1., 1., 0.90],
                ],
            );
        }
    }
}

/// The dark open mouth and stepped lip read as a warp pipe from above the barrier.
fn warp_pipe(mesh: &mut MeshData, frame: Mat4) {
    for i in 0..16 {
        let point = |j: usize, r, y| {
            let a = TAU * j as f32 / 16.;
            frame.transform_point3(vec3(r * a.cos(), y, r * a.sin()))
        };
        for (r0, y0, r1, y1, tint) in [
            (1.42, -7., 1.42, -0.78, [0.09, 0.61, 0.19, 0.]),
            (1.42, -0.78, 1.74, -0.78, [0.07, 0.35, 0.12, 0.]),
            (1.74, -0.78, 1.74, 0., [0.18, 0.83, 0.24, 0.]),
            (1.74, 0., 1.30, 0., [0.36, 0.88, 0.32, 0.]),
            (1.30, 0., 1.30, -4., [0.04, 0.17, 0.06, 0.]),
        ] {
            quad(
                mesh,
                [
                    point(i, r0, y0),
                    point(i, r1, y1),
                    point(i + 1, r1, y1),
                    point(i + 1, r0, y0),
                ],
                [[0.; 2]; 4],
                tint,
                material(0, 0, UNTEXTURED),
            );
        }
    }
}
