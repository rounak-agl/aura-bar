# A minimal Fedora with GNOME Shell, used to test Aura Bar on newer GNOME versions.
ARG FEDORA=45
FROM registry.fedoraproject.org/fedora:${FEDORA}
RUN dnf -y install --setopt=install_weak_deps=False \
        gnome-shell mesa-dri-drivers python3 python3-gobject python3-dbusmock dbus-daemon glib2 \
    && dnf clean all
# Tests run as this user; the system D-Bus (newer GNOME needs one) runs as root.
RUN useradd -m tester
