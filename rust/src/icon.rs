//! 运行时生成程序图标: 绿色圆角底 + 三根白色均衡器竖条,
//! 与源码仓库里的 app.ico 保持同一套视觉, 省掉资源编译环节。

fn sd_round_rect(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = px.abs() - (hw - r);
    let qy = py.abs() - (hh - r);
    let ax = qx.max(0.0);
    let ay = qy.max(0.0);
    let outside = (ax * ax + ay * ay).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

pub fn rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut px = vec![0u8; (size * size * 4) as usize];
    let radius = s * 0.24;
    let half = s * 0.5 - s * 0.02;

    let bars = [
        (s * 0.315, s * 0.150),
        (s * 0.500, s * 0.265),
        (s * 0.685, s * 0.205),
    ];
    let bw = s * 0.055;

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            let d_bg = sd_round_rect(fx - s * 0.5, fy - s * 0.5, half, half, radius);
            let a_bg = clamp01(0.5 - d_bg);

            let mut r = 0x31 as f32;
            let mut g = 0xC2 as f32;
            let mut b = 0x7C as f32;
            let mut a = a_bg * 255.0;

            for (cx, bh) in bars {
                let d = sd_round_rect(fx - cx, fy - s * 0.5, bw, bh, bw);
                let a_bar = clamp01(0.5 - d);
                if a_bar > 0.0 {
                    r = r * (1.0 - a_bar) + 255.0 * a_bar;
                    g = g * (1.0 - a_bar) + 255.0 * a_bar;
                    b = b * (1.0 - a_bar) + 255.0 * a_bar;
                    a = a.max(a_bar * 255.0 * a_bg.max(0.0)) * 1.0;
                    a = a.max(a_bg * 255.0);
                }
            }

            let i = ((y * size + x) * 4) as usize;
            px[i] = r as u8;
            px[i + 1] = g as u8;
            px[i + 2] = b as u8;
            px[i + 3] = a as u8;
        }
    }
    px
}
