"""Private HDR patch, opted into via object data on Stremio's video widget.

This is an experimental interface, not an upstream/public GTK API. Other
GLAreas retain their stock allocation and color state.
"""
from pathlib import Path


def replace(path, old, new):
    source = Path(path).read_text()
    assert source.count(old) == 1, (path, old, source.count(old))
    Path(path).write_text(source.replace(old, new))


replace("gdk/wayland/gdkwaylandcolor.c",
        "!(color->color_manager_supported.transfers & (1 << WP_COLOR_MANAGER_V1_TRANSFER_FUNCTION_SRGB))",
        "!(color->color_manager_supported.transfers & ((1 << WP_COLOR_MANAGER_V1_TRANSFER_FUNCTION_SRGB) | (1 << WP_COLOR_MANAGER_V1_TRANSFER_FUNCTION_ST2084_PQ)))")

# Remember KWin's preferred SDR description; select PQ only for opted-in HDR
# playback. Re-evaluate before painting so GTK chooses the matching swapchain.
replace("gdk/wayland/gdksurface-wayland.c",
        "  gdk_surface_set_color_state (GDK_SURFACE (self), color_state);",
        '''  g_object_set_data_full (G_OBJECT (self), "htpc-preferred-color",
                          gdk_color_state_ref (color_state),
                          (GDestroyNotify) gdk_color_state_unref);
  gdk_surface_set_color_state (GDK_SURFACE (self),
      g_object_get_data (G_OBJECT (self), "htpc-output-pq") ?
      gdk_color_state_get_rec2100_pq () : color_state);''')
# Anchor on the before-paint handler's opening: its body changed in GTK 4.24.
replace("gdk/wayland/gdksurface-wayland.c",
        "on_frame_clock_before_paint (GdkFrameClock *clock,\n"
        "                             GdkSurface     *surface)\n{\n",
        '''on_frame_clock_before_paint (GdkFrameClock *clock,
                             GdkSurface     *surface)
{
  GdkWaylandSurface *self = GDK_WAYLAND_SURFACE (surface);
  GdkColorState *preferred = g_object_get_data (G_OBJECT (surface), "htpc-preferred-color");
  GdkColorState *target = g_object_get_data (G_OBJECT (surface), "htpc-output-pq") ?
      gdk_color_state_get_rec2100_pq () : preferred;
  if (target && !gdk_color_state_equal (gdk_surface_get_color_state (surface), target))
    {
      gdk_surface_set_color_state (surface, target);
      self->color_state_changed = TRUE;
    }
''')

replace("gtk/gtkglarea.c",
        "      if (gdk_gl_context_get_api (priv->context) == GDK_GL_API_GLES)\n        gdk_gl_texture_builder_set_format",
        '''      if (g_object_get_data (G_OBJECT (area), "htpc-float-content"))
        gdk_gl_texture_builder_set_format (priv->texture->builder, GDK_MEMORY_R16G16B16A16_FLOAT_PREMULTIPLIED);
      else if (gdk_gl_context_get_api (priv->context) == GDK_GL_API_GLES)
        gdk_gl_texture_builder_set_format''')
replace("gtk/gtkglarea.c",
        "      if (gdk_gl_context_get_api (priv->context) == GDK_GL_API_GLES)\n        glTexImage2D",
        '''      if (g_object_get_data (G_OBJECT (area), "htpc-float-content"))
        glTexImage2D (GL_TEXTURE_2D, 0, GL_RGBA16F, width, height, 0, GL_RGBA, GL_HALF_FLOAT, NULL);
      else if (gdk_gl_context_get_api (priv->context) == GDK_GL_API_GLES)
        glTexImage2D''')
replace("gtk/gtkglarea.c",
        "      texture->gl_texture = gdk_gl_texture_builder_build (texture->builder,",
        '''      if (g_object_get_data (G_OBJECT (area), "htpc-float-content"))
        gdk_gl_texture_builder_set_color_state (texture->builder,
            g_object_get_data (G_OBJECT (area), "htpc-pq-content") ?
            gdk_color_state_get_rec2100_pq () : gdk_color_state_get_srgb ());
      texture->gl_texture = gdk_gl_texture_builder_build (texture->builder,''')
replace("gtk/gtkglarea.c",
        "      if (gdk_gl_context_export_dmabuf (priv->context,",
        '''      /* NVIDIA's DMA-BUF download fallback leaks per-frame allocations
       * for this float texture when the Vulkan renderer cannot import it.
       * Keep the GL texture so GTK uses its direct texture download instead.
       * Other widgets (including WebKit) retain their normal DMA-BUF path. */
      if (!g_object_get_data (G_OBJECT (area), "htpc-float-content") &&
          gdk_gl_context_export_dmabuf (priv->context,''')
replace("gtk/gtkglarea.c",
        "          gdk_dmabuf_texture_builder_set_premultiplied (builder, TRUE);",
        '''          gdk_dmabuf_texture_builder_set_premultiplied (builder, TRUE);
          gdk_dmabuf_texture_builder_set_color_state (builder, gdk_texture_get_color_state (texture->gl_texture));''')
