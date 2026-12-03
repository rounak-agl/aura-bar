// A GPU shader effect that works across GNOME Shell versions.
//
// GNOME 46-50 have Shell.GLSLEffect. GNOME 51 removed it in favour of
// Clutter.ShaderEffect with a Cogl.Snippet. Both run the same GLSL source;
// this module hides the difference behind setFloats(name, values).

import GObject from 'gi://GObject';
import Clutter from 'gi://Clutter';
import Cogl from 'gi://Cogl';
import Shell from 'gi://Shell';

const classes = new Map();

/** The effect class for one shader. Built once, on first use (inside enable()). */
function effectClass(declarations, code) {
    const key = declarations + code;
    if (classes.has(key))
        return classes.get(key);

    const cls = Shell.GLSLEffect
        ? GObject.registerClass(class AuraGLSLEffect extends Shell.GLSLEffect {
            vfunc_build_pipeline() {
                this.add_glsl_snippet(Cogl.SnippetHook.FRAGMENT, declarations, code, true);
            }

            setFloats(name, values) {
                let loc = this._locations?.get(name);
                if (loc === undefined) {
                    this._locations ??= new Map();
                    loc = this.get_uniform_location(name);
                    this._locations.set(name, loc);
                }
                this.set_uniform_float(loc, values.length, values);
            }
        })
        : GObject.registerClass(class AuraShaderEffect extends Clutter.ShaderEffect {
            vfunc_get_static_snippet() {
                const snippet = Cogl.Snippet.new(Cogl.SnippetHook.FRAGMENT, declarations, null);
                snippet.set_replace(code);
                return snippet;
            }

            setFloats(name, values) {
                this.set_uniform_value(name, shaderValue(values));
            }
        });
    classes.set(key, cls);
    return cls;
}

/** A GValue holding a float, vec2, vec3 or vec4 for Clutter.ShaderEffect. */
function shaderValue(values) {
    const v = new GObject.Value();
    v.init(Clutter.ShaderFloat.$gtype);
    Clutter.value_set_shader_float(v, values);
    return v;
}

/** Make a shader effect; call setFloats(name, [..]) for uniforms, then queue_repaint(). */
export function createShaderEffect(declarations, code) {
    const Cls = effectClass(declarations, code);
    return new Cls();
}
