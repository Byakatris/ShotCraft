use crate::diagnostics;

/// Offscreen GL coverage FBO for single-layer Marker rendering (max-coverage pass + single alpha composite).
pub struct MarkerGlState {
    target_fbo: Option<glow::Framebuffer>,
    prog_cov: Option<glow::Program>,
    loc_screen_size: Option<glow::UniformLocation>,
    prog_comp: Option<glow::Program>,
    loc_comp_tex: Option<glow::UniformLocation>,
    loc_comp_color: Option<glow::UniformLocation>,
    vbo: Option<glow::Buffer>,
    ebo: Option<glow::Buffer>,
    vao: Option<glow::VertexArray>,
    scratch_fbo: Option<glow::Framebuffer>,
    scratch_tex: Option<glow::Texture>,
    tex_w: u32,
    tex_h: u32,
    failed: bool,
}

/// Reinterpret a packed slice of `f32`/`u32` (no padding or uninitialized bytes) as `&[u8]` for GL upload.
unsafe fn as_u8_slice<T: Copy>(s: &[T]) -> &[u8] {
    // SAFETY: Callers pass `&[f32]` or `&[u32]`, which have no padding bytes and are tightly packed.
    unsafe { std::slice::from_raw_parts(s.as_ptr().cast::<u8>(), std::mem::size_of_val(s)) }
}

impl MarkerGlState {
    pub(super) fn new() -> Self {
        Self {
            target_fbo: None,
            prog_cov: None,
            loc_screen_size: None,
            prog_comp: None,
            loc_comp_tex: None,
            loc_comp_color: None,
            vbo: None,
            ebo: None,
            vao: None,
            scratch_fbo: None,
            scratch_tex: None,
            tex_w: 0,
            tex_h: 0,
            failed: false,
        }
    }

    pub fn set_target_fbo(&mut self, fbo: Option<glow::Framebuffer>) {
        self.target_fbo = fbo;
    }

    fn compile_program(
        gl: &glow::Context,
        vert_src: &str,
        frag_src: &str,
        attribs: &[(u32, &str)],
    ) -> Result<glow::Program, String> {
        use glow::HasContext;
        // SAFETY: Current GL context is active on this thread; shaders and program are created, linked, and cleaned up via glow handles.
        unsafe {
            let vs = gl.create_shader(glow::VERTEX_SHADER)?;
            gl.shader_source(vs, vert_src);
            gl.compile_shader(vs);
            if !gl.get_shader_compile_status(vs) {
                let log = gl.get_shader_info_log(vs);
                gl.delete_shader(vs);
                return Err(format!("Marker vertex shader error: {log}"));
            }

            let fs = gl.create_shader(glow::FRAGMENT_SHADER)?;
            gl.shader_source(fs, frag_src);
            gl.compile_shader(fs);
            if !gl.get_shader_compile_status(fs) {
                let log = gl.get_shader_info_log(fs);
                gl.delete_shader(vs);
                gl.delete_shader(fs);
                return Err(format!("Marker fragment shader error: {log}"));
            }

            let prog = gl.create_program()?;
            gl.attach_shader(prog, vs);
            gl.attach_shader(prog, fs);
            for &(loc, name) in attribs {
                gl.bind_attrib_location(prog, loc, name);
            }
            gl.link_program(prog);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            if !gl.get_program_link_status(prog) {
                let log = gl.get_program_info_log(prog);
                gl.delete_program(prog);
                return Err(format!("Marker program link error: {log}"));
            }
            Ok(prog)
        }
    }

    fn ensure_init(&mut self, gl: &glow::Context) -> bool {
        if self.failed {
            return false;
        }
        if self.prog_cov.is_some() {
            return true;
        }
        let sv = egui_glow::ShaderVersion::get(gl);
        let ver = sv.version_declaration();
        let new_iface = sv.is_new_shader_interface();
        let precision = if matches!(
            sv,
            egui_glow::ShaderVersion::Es100 | egui_glow::ShaderVersion::Es300
        ) {
            "precision mediump float;\n"
        } else {
            ""
        };

        let (cov_vs, cov_fs, comp_vs, comp_fs) = if new_iface {
            (
                format!(
                    "{ver}{precision}uniform vec2 u_screen_size;\nin vec2 a_pos;\nin float a_cov;\nout float v_cov;\nvoid main() {{\n  gl_Position = vec4(2.0 * a_pos.x / u_screen_size.x - 1.0, 1.0 - 2.0 * a_pos.y / u_screen_size.y, 0.0, 1.0);\n  v_cov = a_cov;\n}}\n"
                ),
                format!(
                    "{ver}{precision}in float v_cov;\nout vec4 f_color;\nvoid main() {{\n  f_color = vec4(v_cov, v_cov, v_cov, v_cov);\n}}\n"
                ),
                format!(
                    "{ver}{precision}in vec2 a_pos_ndc;\nin vec2 a_uv;\nout vec2 v_uv;\nvoid main() {{\n  gl_Position = vec4(a_pos_ndc, 0.0, 1.0);\n  v_uv = a_uv;\n}}\n"
                ),
                format!(
                    "{ver}{precision}uniform sampler2D u_tex;\nuniform vec4 u_color;\nin vec2 v_uv;\nout vec4 f_color;\nvoid main() {{\n  float cov = texture(u_tex, v_uv).r;\n  float a = cov * u_color.a;\n  f_color = vec4(u_color.rgb * a, a);\n}}\n"
                ),
            )
        } else {
            (
                format!(
                    "{ver}{precision}uniform vec2 u_screen_size;\nattribute vec2 a_pos;\nattribute float a_cov;\nvarying float v_cov;\nvoid main() {{\n  gl_Position = vec4(2.0 * a_pos.x / u_screen_size.x - 1.0, 1.0 - 2.0 * a_pos.y / u_screen_size.y, 0.0, 1.0);\n  v_cov = a_cov;\n}}\n"
                ),
                format!(
                    "{ver}{precision}varying float v_cov;\nvoid main() {{\n  gl_FragColor = vec4(v_cov, v_cov, v_cov, v_cov);\n}}\n"
                ),
                format!(
                    "{ver}{precision}attribute vec2 a_pos_ndc;\nattribute vec2 a_uv;\nvarying vec2 v_uv;\nvoid main() {{\n  gl_Position = vec4(a_pos_ndc, 0.0, 1.0);\n  v_uv = a_uv;\n}}\n"
                ),
                format!(
                    "{ver}{precision}uniform sampler2D u_tex;\nuniform vec4 u_color;\nvarying vec2 v_uv;\nvoid main() {{\n  float cov = texture2D(u_tex, v_uv).r;\n  float a = cov * u_color.a;\n  gl_FragColor = vec4(u_color.rgb * a, a);\n}}\n"
                ),
            )
        };

        let prog_cov =
            match Self::compile_program(gl, &cov_vs, &cov_fs, &[(0, "a_pos"), (1, "a_cov")]) {
                Ok(p) => p,
                Err(e) => {
                    diagnostics::log_error("marker_gl.cov", &e);
                    self.failed = true;
                    return false;
                }
            };
        let prog_comp = match Self::compile_program(
            gl,
            &comp_vs,
            &comp_fs,
            &[(0, "a_pos_ndc"), (1, "a_uv")],
        ) {
            Ok(p) => p,
            Err(e) => {
                diagnostics::log_error("marker_gl.comp", &e);
                // SAFETY: `prog_cov` was created in this context above and is deleted on init failure.
                unsafe {
                    glow::HasContext::delete_program(gl, prog_cov);
                }
                self.failed = true;
                return false;
            }
        };

        use glow::HasContext;
        // SAFETY: Current GL context is active; creating GL buffers, optional VAO, and scratch FBO with valid handles.
        unsafe {
            self.loc_screen_size = gl.get_uniform_location(prog_cov, "u_screen_size");
            self.loc_comp_tex = gl.get_uniform_location(prog_comp, "u_tex");
            self.loc_comp_color = gl.get_uniform_location(prog_comp, "u_color");
            self.prog_cov = Some(prog_cov);
            self.prog_comp = Some(prog_comp);
            self.vbo = gl.create_buffer().ok();
            self.ebo = gl.create_buffer().ok();
            self.vao = gl.create_vertex_array().ok();
            self.scratch_fbo = gl.create_framebuffer().ok();
            if self.vbo.is_none() || self.ebo.is_none() || self.scratch_fbo.is_none() {
                self.failed = true;
                self.destroy(gl);
                return false;
            }
        }
        true
    }

    fn ensure_scratch_tex(&mut self, gl: &glow::Context, w: u32, h: u32) -> bool {
        if self.tex_w == w && self.tex_h == h && self.scratch_tex.is_some() {
            return true;
        }
        use glow::HasContext;
        let Some(fbo) = self.scratch_fbo else {
            return false;
        };
        // SAFETY: Current GL context is active; allocating/resizing a standard RGBA8 2D texture and attaching it to `fbo`.
        unsafe {
            let tex = match self.scratch_tex {
                Some(t) => t,
                None => match gl.create_texture() {
                    Ok(t) => {
                        self.scratch_tex = Some(t);
                        t
                    }
                    Err(_) => return false,
                },
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R8 as i32,
                w as i32,
                h as i32,
                0,
                glow::RED,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            let mut status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    w as i32,
                    h as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.target_fbo);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return false;
            }
        }
        self.tex_w = w;
        self.tex_h = h;
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_stroke(
        &mut self,
        gl: &glow::Context,
        info: &egui::PaintCallbackInfo,
        restore_fbo: Option<glow::Framebuffer>,
        vertices: &[f32],
        indices: &[u32],
        color_rgb: [f32; 3],
        alpha: f32,
        bounds_logical: egui::Rect,
    ) {
        if vertices.is_empty() || indices.is_empty() {
            return;
        }
        let target_fbo = restore_fbo.or(self.target_fbo);
        let screen_w = info.screen_size_px[0].max(1);
        let screen_h = info.screen_size_px[1].max(1);
        let ppp = info.pixels_per_point.max(1e-3);
        let clip = bounds_logical.intersect(info.clip_rect);
        if !clip.is_positive() {
            return;
        }

        let sw = screen_w as i32;
        let sh = screen_h as i32;
        let px0 = (clip.min.x * ppp).floor() as i32;
        let px1 = (clip.max.x * ppp).ceil() as i32;
        let py0_top = (clip.min.y * ppp).floor() as i32;
        let py1_top = (clip.max.y * ppp).ceil() as i32;

        let bx = px0.clamp(0, sw);
        let bx1 = px1.clamp(0, sw);
        let by = (sh - py1_top).clamp(0, sh);
        let by1 = (sh - py0_top).clamp(0, sh);
        let bw = bx1 - bx;
        let bh = by1 - by;
        if bw <= 0 || bh <= 0 {
            return;
        }

        if !self.ensure_init(gl) || !self.ensure_scratch_tex(gl, screen_w, screen_h) {
            return;
        }
        let (
            Some(prog_cov),
            Some(prog_comp),
            Some(vbo),
            Some(ebo),
            Some(scratch_fbo),
            Some(scratch_tex),
        ) = (
            self.prog_cov,
            self.prog_comp,
            self.vbo,
            self.ebo,
            self.scratch_fbo,
            self.scratch_tex,
        )
        else {
            return;
        };

        use glow::HasContext;
        // SAFETY: Current GL context is active during `egui_glow` callback; all handles, buffer sizes, and attribute strides match our packed `[f32; 3]` and `[f32; 4]` arrays, and `target_fbo` is restored before returning.
        unsafe {
            gl.bind_vertex_array(self.vao);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(scratch_fbo));
            gl.viewport(0, 0, sw, sh);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(bx, by, bw, bh);
            gl.color_mask(true, true, true, true);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);

            gl.enable(glow::BLEND);
            gl.blend_equation(glow::MAX);
            gl.blend_func(glow::ONE, glow::ONE);

            gl.use_program(Some(prog_cov));
            gl.uniform_2_f32(
                self.loc_screen_size.as_ref(),
                screen_w as f32 / ppp,
                screen_h as f32 / ppp,
            );

            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, as_u8_slice(vertices), glow::STREAM_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                as_u8_slice(indices),
                glow::STREAM_DRAW,
            );

            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 12, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 1, glow::FLOAT, false, 12, 8);
            gl.draw_elements(glow::TRIANGLES, indices.len() as i32, glow::UNSIGNED_INT, 0);

            gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
            gl.viewport(0, 0, sw, sh);
            gl.scissor(bx, by, bw, bh);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func_separate(
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
            );

            gl.use_program(Some(prog_comp));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(scratch_tex));
            gl.uniform_1_i32(self.loc_comp_tex.as_ref(), 0);
            gl.uniform_4_f32(
                self.loc_comp_color.as_ref(),
                color_rgb[0],
                color_rgb[1],
                color_rgb[2],
                alpha,
            );

            let u0 = bx as f32 / screen_w as f32;
            let u1 = bx1 as f32 / screen_w as f32;
            let v0 = by as f32 / screen_h as f32;
            let v1 = by1 as f32 / screen_h as f32;
            let nx0 = 2.0 * u0 - 1.0;
            let nx1 = 2.0 * u1 - 1.0;
            let ny0 = 2.0 * v0 - 1.0;
            let ny1 = 2.0 * v1 - 1.0;
            let quad: [f32; 16] = [
                nx0, ny0, u0, v0, nx1, ny0, u1, v0, nx1, ny1, u1, v1, nx0, ny1, u0, v1,
            ];
            let quad_idx: [u32; 6] = [0, 1, 2, 0, 2, 3];
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, as_u8_slice(&quad), glow::STREAM_DRAW);
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                as_u8_slice(&quad_idx),
                glow::STREAM_DRAW,
            );
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 16, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, 16, 8);
            gl.draw_elements(glow::TRIANGLES, 6, glow::UNSIGNED_INT, 0);

            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        use glow::HasContext;
        // SAFETY: Current GL context is active during `GlEguiWindow::drop`; all owned GL objects are deleted at most once.
        unsafe {
            if let Some(t) = self.scratch_tex.take() {
                gl.delete_texture(t);
            }
            if let Some(f) = self.scratch_fbo.take() {
                gl.delete_framebuffer(f);
            }
            if let Some(v) = self.vao.take() {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.vbo.take() {
                gl.delete_buffer(b);
            }
            if let Some(b) = self.ebo.take() {
                gl.delete_buffer(b);
            }
            if let Some(p) = self.prog_cov.take() {
                gl.delete_program(p);
            }
            if let Some(p) = self.prog_comp.take() {
                gl.delete_program(p);
            }
        }
        self.tex_w = 0;
        self.tex_h = 0;
    }
}
