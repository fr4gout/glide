// Wayland applications can supply their own cursor surfaces, so their Clutter
// actors do not necessarily advertise a cursor type. Match the compositor's
// actual cursor texture against installed Xcursor theme images instead. Only the
// small cursor texture is read, never desktop pixels. Report whether it has
// visible pixels separately from its exact theme match so callers can choose
// an animated arrow fallback without showing an invented invisible cursor.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';

const groups = [
    [0, 'default arrow left_ptr top_left_arrow'],
    [1, 'pointer hand2 hand pointing_hand'],
    [2, 'text xterm ibeam'],
    [4, 'wait watch progress'],
    [5, 'ew-resize e-resize w-resize col-resize sb_h_double_arrow left_side right_side'],
    [6, 'ns-resize n-resize s-resize row-resize sb_v_double_arrow top_side bottom_side'],
    [7, 'nwse-resize nw-resize se-resize bd_double_arrow top_left_corner bottom_right_corner'],
    [8, 'nesw-resize ne-resize sw-resize fd_double_arrow top_right_corner bottom_left_corner'],
    [10, 'zoom-in'], [11, 'zoom-out'], [12, 'move all-scroll fleur all-resize'],
    [13, 'not-allowed no-drop forbidden'], [14, 'crosshair cross tcross'],
    [15, 'help question_arrow'], [16, 'up-arrow center_ptr'],
    [17, 'grab openhand'], [18, 'grabbing closedhand'],
];
const MAX_DIMENSION = 256;
const MAX_FILE = 8 * 1024 * 1024;
const MAX_TOC = 1024;
const MAX_THEMES = 8;
const MAX_ROOTS = 12;
const validTheme = name => typeof name === 'string' && /^[\w .+-]{1,100}$/.test(name) && name !== '.' && name !== '..';
const checksum = data => GLib.compute_checksum_for_data(GLib.ChecksumType.SHA256, data);
const key = (w, h, x, y, bytes) => `${w}:${h}:${x}:${y}:${checksum(bytes)}`;

function getRoots() {
    const home = GLib.get_home_dir();
    const configured = (GLib.getenv('XCURSOR_PATH') ?? '').split(':').filter(Boolean)
        .map(path => path.startsWith('~/') ? home + path.slice(1) : path);
    const roots = [...configured, GLib.build_filenamev([GLib.get_user_data_dir(), 'icons']),
        GLib.build_filenamev([home, '.icons']), ...GLib.get_system_data_dirs().map(path => GLib.build_filenamev([path, 'icons'])),
        '/usr/share/icons'];
    return [...new Set(roots.filter(path => GLib.path_is_absolute(path)))].slice(0, MAX_ROOTS);
}

async function query(file, cancel) {
    try {
        return await new Promise((resolve, reject) => file.query_info_async('standard::type,standard::size',
            Gio.FileQueryInfoFlags.NONE, GLib.PRIORITY_DEFAULT, cancel, (source, result) => {
                try { resolve(source.query_info_finish(result)); } catch (e) { reject(e); }
            }));
    } catch (_) { return null; }
}

async function load(file, cancel, limit) {
    try {
        const info = await query(file, cancel);
        if (!info) return null;
        if (info.get_file_type() !== Gio.FileType.REGULAR || info.get_size() > limit)
            return null;
        const [bytes] = await new Promise((resolve, reject) => file.load_bytes_async(cancel, (source, result) => {
            try { resolve(source.load_bytes_finish(result)); } catch (e) { reject(e); }
        }));
        if (bytes.get_size() > limit)
            return null;
        return bytes.get_data();
    } catch (_) { return null; }
}

function addImages(bytes, shape, index) {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const u32 = offset => view.getUint32(offset, true);
    if (view.byteLength < 16 || u32(0) !== 0x72756358)
        return;
    const toc = u32(4), count = u32(12);
    if (toc < 16 || count > MAX_TOC || toc + count * 12 > view.byteLength)
        return;
    for (let i = 0; i < count; i++) {
        const pos = toc + i * 12;
        if (u32(pos) !== 0xfffd0002)
            continue;
        const frame = u32(pos + 8);
        if (frame + 36 > view.byteLength || u32(frame + 4) !== 0xfffd0002)
            continue;
        const hlen = u32(frame), w = u32(frame + 16), h = u32(frame + 20), x = u32(frame + 24), y = u32(frame + 28);
        if (hlen < 36 || !w || !h || w > MAX_DIMENSION || h > MAX_DIMENSION || x >= w || y >= h ||
            frame + hlen + w * h * 4 > view.byteLength)
            continue;
        // Xcursor stores premultiplied BGRA (little-endian ARGB32).
        const signature = key(w, h, x, y, bytes.subarray(frame + hlen, frame + hlen + w * h * 4));
        const previous = index.get(signature);
        // A theme can reuse identical artwork for different actions. If the
        // match is not unambiguous, keep the original cursor.
        index.set(signature, previous === undefined || previous === shape ? shape : null);
    }
}

async function buildIndex(cancel) {
    const index = new Map();
    const roots = getRoots();
    const queue = [Meta.prefs_get_cursor_theme?.(), GLib.getenv('XCURSOR_THEME'), 'default', 'Adwaita'].filter(validTheme);
    const visited = new Set();
    while (queue.length && visited.size < MAX_THEMES && !cancel.is_cancelled()) {
        const theme = queue.shift();
        if (visited.has(theme))
            continue;
        visited.add(theme);
        const dirs = roots.map(root => GLib.build_filenamev([root, theme]));
        for (const dir of dirs) {
            const themeFile = Gio.File.new_for_path(GLib.build_filenamev([dir, 'index.theme']));
            const data = await load(themeFile, cancel, 128 * 1024);
            if (!data) continue;
            try {
                const ini = new GLib.KeyFile();
                ini.load_from_data(new TextDecoder().decode(data), data.length, GLib.KeyFileFlags.NONE);
                const parents = ini.get_string('Icon Theme', 'Inherits').split(',').map(s => s.trim()).filter(validTheme);
                queue.unshift(...parents);
            } catch (_) { /* No inherited cursor theme. */ }
        }
        const cursorDirs = [];
        for (const dir of dirs) {
            const folder = GLib.build_filenamev([dir, 'cursors']);
            const info = await query(Gio.File.new_for_path(folder), cancel);
            if (info?.get_file_type() === Gio.FileType.DIRECTORY) cursorDirs.push(folder);
        }
        for (const [shape, names] of groups) {
            for (const name of names.split(' ')) {
                if (cancel.is_cancelled()) return index;
                for (const dir of cursorDirs) {
                    const file = Gio.File.new_for_path(GLib.build_filenamev([dir, name]));
                    const bytes = await load(file, cancel, MAX_FILE);
                    if (!bytes) continue;
                    addImages(bytes, shape, index);
                    break;
                }
            }
        }
    }
    return index;
}

async function readSprite(sprite) {
    const w = sprite.get_width(), h = sprite.get_height();
    const stream = Gio.MemoryOutputStream.new_resizable();
    try {
        // composite_to_stream takes the supplied texture. Here that texture is
        // exclusively the native cursor, not a screenshot or framebuffer.
        const pixbuf = await new Promise((resolve, reject) => Shell.Screenshot.composite_to_stream(
            sprite, 0, 0, w, h, 1, null, 0, 0, 1, stream, (_, result) => {
                try { resolve(Shell.Screenshot.composite_to_stream_finish(result)); } catch (e) { reject(e); }
            }));
        const channels = pixbuf.get_n_channels(), stride = pixbuf.get_rowstride();
        if (pixbuf.get_width() !== w || pixbuf.get_height() !== h || (channels !== 3 && channels !== 4))
            return null;
        const pixels = pixbuf.get_pixels(), bytes = new Uint8Array(w * h * 4);
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const src = y * stride + x * channels, dst = (y * w + x) * 4;
                const a = channels === 4 ? pixels[src + 3] : 255;
                for (let c = 0; c < 3; c++) bytes[dst + c] = Math.round(pixels[src + 2 - c] * a / 255);
                bytes[dst + 3] = a;
            }
        }
        return bytes;
    } finally { stream.close(null); }
}

export class CursorMatcher {
    constructor() {
        this._cancel = new Gio.Cancellable();
        // Keep the active GJS texture wrapper alive between frames. Losing it
        // would trigger another readback and reset motion during a shake.
        this._current = null;
        this._lastRead = 0;
        this._index = null;
        this._inFlight = false;
        this._canRead = Boolean(Shell.Screenshot.composite_to_stream && Shell.Screenshot.composite_to_stream_finish);
        if (this._canRead)
            buildIndex(this._cancel).then(index => this._index = index).catch(() => this._index = new Map());
        else
            this._index = new Map();
    }

    // A compositor may reuse a texture object while its pixels change.
    invalidate() {
        this._current = null;
    }

    lookup(sprite, hot) {
        if (!sprite || !this._canRead || this._cancel.is_cancelled()) return null;
        const w = sprite.get_width(), h = sprite.get_height(), [x, y] = hot;
        if (w <= 0 || h <= 0 || w > MAX_DIMENSION || h > MAX_DIMENSION)
            return null;
        const geometry = `${w}:${h}:${x}:${y}`;
        const cached = this._current;
        if (cached?.sprite === sprite && cached.geometry === geometry) {
            return {visible: cached.visible, shape: cached.signature === null ? null : this._index?.get(cached.signature) ?? null};
        }
        const now = GLib.get_monotonic_time();
        // At most one small GPU read in flight. Cursor visibility does not
        // depend on the theme index: establish it even while themes load.
        if (this._inFlight || now - this._lastRead < 50000) return null;
        this._inFlight = true;
        this._lastRead = now;
        const entry = {sprite, geometry, visible: null, signature: null};
        this._current = entry;
        readSprite(sprite).then(bytes => {
            if (this._cancel.is_cancelled() || this._current !== entry || !bytes) return;
            entry.visible = false;
            for (let i = 3; i < bytes.length; i += 4) {
                if (bytes[i] !== 0) { entry.visible = true; break; }
            }
            // An invalid hotspot prevents exact matching, but not a reliable
            // visibility check. A fully transparent cursor must stay hidden.
            if (entry.visible && Number.isInteger(x) && Number.isInteger(y) && x >= 0 && y >= 0 && x < w && y < h)
                entry.signature = key(w, h, x, y, bytes);
        }).catch(() => { /* Keep the native cursor if texture readback fails. */ })
            .finally(() => this._inFlight = false);
        return null;
    }

    destroy() { this._cancel.cancel(); }
}
