# Repackages the prebuilt binary attached to the GitHub release (built by .github/workflows/release.yml).
# Building from source on COPR would need network access (crates.io + prebuilt Skia binaries).
%global debug_package %{nil}
%global __strip /bin/true

Name:           loom-launcher
Version:        0.1.2
Release:        1%{?dist}
Summary:        Universal gaming launcher (Steam, Battle.net, Minecraft, modding)
License:        GPL-3.0-only
URL:            https://github.com/K0bus/Loom-Launcher
Source0:        %{url}/releases/download/v%{version}/%{name}-%{version}-linux-x86_64.tar.gz
ExclusiveArch:  x86_64
BuildRequires:  desktop-file-utils
Requires:       hicolor-icon-theme
# Libraries loaded at runtime (dlopen) by the Slint/winit stack, not detected automatically
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       libwayland-client
Requires:       libwayland-cursor
Requires:       libwayland-egl
Requires:       mesa-libGL
Requires:       mesa-libEGL
Requires:       libX11
Requires:       libXcursor
Requires:       libXrandr
Requires:       libXi
Requires:       dbus-libs

%description
Loom Launcher is a gaming launcher for Linux with a native Slint interface.
It brings together your Steam and Battle.net libraries, a Minecraft studio,
a mod manager (Bethesda, Nexus Mods nxm:// links) and a hardware monitor.

%prep
%autosetup -n %{name}-%{version}-linux-x86_64

%build
# Nothing to build: the binary is prebuilt.

%install
install -Dpm0755 loom-launcher %{buildroot}%{_bindir}/loom-launcher
install -Dpm0644 loom-launcher.desktop %{buildroot}%{_datadir}/applications/loom-launcher.desktop
install -Dpm0644 loom-launcher.png %{buildroot}%{_datadir}/icons/hicolor/128x128/apps/loom-launcher.png

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/loom-launcher.desktop

%files
%license LICENSE
%{_bindir}/loom-launcher
%{_datadir}/applications/loom-launcher.desktop
%{_datadir}/icons/hicolor/128x128/apps/loom-launcher.png

%changelog
* Sat Dec 12 2026 K0bus <noreply@github.com> - 0.1.2-1
- Release 0.1.2
