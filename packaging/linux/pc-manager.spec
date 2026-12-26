Name:           pc-manager
Version:        %{koba_version}
Release:        %{koba_release}
Summary:        Koba PC Manager
License:        MIT
URL:            https://github.com/KobaProduction/pc-manager
Requires:       systemd, xdg-utils, libX11, libxkbcommon, libwayland-client, libglvnd-glx, libglvnd-egl
Requires:       libXcursor, libXi, libXrandr, libXinerama, libXScrnSaver, libxkbcommon-x11
Recommends:     polkit
%global debug_package %{nil}

%description
Native desktop manager with a user session, tray and system diagnostics.

%install
mkdir -p %{buildroot}
cp -a "%{koba_payload}"/. %{buildroot}/

%post
/usr/lib/pc-manager/package-lifecycle configure

%preun
if [ "$1" -eq 0 ]; then
    /usr/lib/pc-manager/package-lifecycle remove
fi

%postun
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload
fi

%files
%{_bindir}/pc-manager
%dir /usr/lib/pc-manager
/usr/lib/pc-manager/*
/usr/lib/systemd/system/pc-manager-core.service
/usr/lib/systemd/user/pc-manager-session.service
/etc/xdg/autostart/pc-manager.desktop
%{_datadir}/applications/production.koba.PCManager.desktop
%{_datadir}/icons/hicolor/scalable/apps/production.koba.PCManager.svg
%license %{_datadir}/doc/pc-manager/copyright
%license %{_datadir}/doc/pc-manager/third-party-notices.txt
