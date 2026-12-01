"""Adds "Open in S-term" to the right-click menu of Files (Nautilus), on a folder and on the background of one.

install.sh copies it to ~/.local/share/nautilus-python/extensions. Needs the nautilus-python package
(python3-nautilus on Debian and Ubuntu).
"""

import os
import shutil

from gi.repository import Gio, GObject, Nautilus


def s_term():
    installed = os.path.expanduser("~/.local/bin/s-term")
    return installed if os.access(installed, os.X_OK) else shutil.which("s-term")


def open_in(_item, path):
    # Files runs as a systemd service, which takes its children down when it quits: give S-term its own scope.
    argv = [s_term()]
    if shutil.which("systemd-run"):
        argv = ["systemd-run", "--user", "--scope", "--collect", "--quiet", "--slice=app.slice", "--"] + argv
    launcher = Gio.SubprocessLauncher.new(Gio.SubprocessFlags.NONE)
    launcher.set_cwd(path)
    for var in ("GIO_LAUNCHED_DESKTOP_FILE", "GIO_LAUNCHED_DESKTOP_FILE_PID", "DESKTOP_STARTUP_ID", "XDG_ACTIVATION_TOKEN"):
        launcher.unsetenv(var)  # these are about Files, not S-term
    launcher.spawnv(argv)


class STermMenu(GObject.GObject, Nautilus.MenuProvider):
    def _items(self, name, folder):
        # No local path: trash, recent files, a network place that isn't mounted.
        path = folder.get_location().get_path()
        if not path or not os.path.isdir(path) or not s_term():
            return []
        item = Nautilus.MenuItem(name=f"STermMenu::{name}", label="Open in S-term", tip="Open a terminal in this folder", icon="s-term")
        item.connect("activate", open_in, path)
        return [item]

    # Nautilus before 43 passes the window first, so take the last argument.
    def get_background_items(self, *args):
        return self._items("background", args[-1])

    def get_file_items(self, *args):
        files = args[-1]
        return self._items("folder", files[0]) if len(files) == 1 and files[0].is_directory() else []
