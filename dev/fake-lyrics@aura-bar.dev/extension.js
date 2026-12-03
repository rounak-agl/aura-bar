// Test double for spotify-lyrics: same panel role, class name and `_label`
// field that Aura Bar's LyricWatcher looks for. Changes line every 2 s.
import GObject from 'gi://GObject';
import GLib from 'gi://GLib';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const LINES = ['first line of the song', 'second line', 'and a third', 'back to the start'];

const MusicLyricsIndicator = GObject.registerClass(
class MusicLyricsIndicator extends PanelMenu.Button {
    _init() {
        super._init(0.5, 'Fake lyrics');
        this._label = new St.Label({text: 'No music playing'});
        this.add_child(this._label);
    }
});

export default class FakeLyrics extends Extension {
    enable() {
        this._indicator = new MusicLyricsIndicator();
        Main.panel.addToStatusArea('music-lyrics-indicator', this._indicator);
        let n = 0;
        this._id = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 2000, () => {
            this._indicator._label.set_text(LINES[n++ % LINES.length]);
            return GLib.SOURCE_CONTINUE;
        });
    }

    disable() {
        GLib.source_remove(this._id);
        this._indicator.destroy();
        this._indicator = null;
    }
}
