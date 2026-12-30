%global debug_package %{nil}

# Replaced by scripts/build-srpm.sh. The source tarball keeps the raw Cargo
# version; RPM Version must not contain a hyphen.
%global _alcor_source_version @ALCOR_VERSION@
%global _alcor_rpm_version %(echo %{_alcor_source_version} | tr '-' '.')

Name:           sirius-os-audio-converter
Version:        %{_alcor_rpm_version}
Release:        1%{?dist}
Summary:        Native audio converter for Sirius OS
License:        MIT
URL:            https://github.com/jonathonp3/sirius-os-audio-converter
BuildArch:      x86_64

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  make
BuildRequires:  binutils
BuildRequires:  pkgconf-pkg-config
BuildRequires:  gtk4-devel
BuildRequires:  libadwaita-devel

Requires:       gtk4
Requires:       libadwaita
Requires:       ffmpeg
Requires:       yt-dlp

Source0:        sirius-os-audio-converter-%{_alcor_source_version}.tar.gz
Source1:        sirius-os-audio-converter-%{_alcor_source_version}-vendor.tar.xz

%description
Alcor is the native audio converter for Sirius OS. It is a Rust GTK4 and
libadwaita application with a conversion queue, presets, metadata editing,
optional artwork, and yt-dlp URL audio import.

This package installs the Alcor binary, desktop entry, SVG and PNG icons,
AppStream metadata, license, and README. It uses the Wolf-OS FFmpeg/FFprobe
and yt-dlp packages rather than bundling static tools.

%prep
%setup -q -n sirius-os-audio-converter-%{_alcor_source_version}
tar -xJf %{SOURCE1}
mkdir -p .cargo
cat > .cargo/config.toml <<'EOF'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
EOF

%build
export CARGO_NET_OFFLINE=true
cargo build --release --locked --offline

%install
install -Dpm0755 target/release/alcor %{buildroot}%{_bindir}/alcor
install -Dpm0644 packaging/org.siriusos.Alcor.desktop \
  %{buildroot}%{_datadir}/applications/org.siriusos.Alcor.desktop
install -Dpm0644 packaging/org.siriusos.Alcor.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/org.siriusos.Alcor.svg
install -Dpm0644 packaging/org.siriusos.Alcor.png \
  %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/org.siriusos.Alcor.png
install -Dpm0644 packaging/org.siriusos.Alcor.metainfo.xml \
  %{buildroot}%{_datadir}/metainfo/org.siriusos.Alcor.metainfo.xml

%post
update-desktop-database -q %{_datadir}/applications 2>/dev/null || :
gtk-update-icon-cache -q %{_datadir}/icons/hicolor 2>/dev/null || :
appstreamcli refresh-cache --force 2>/dev/null || :

%postun
update-desktop-database -q %{_datadir}/applications 2>/dev/null || :
gtk-update-icon-cache -q %{_datadir}/icons/hicolor 2>/dev/null || :
appstreamcli refresh-cache --force 2>/dev/null || :

%files
%{_bindir}/alcor
%{_datadir}/applications/org.siriusos.Alcor.desktop
%{_datadir}/icons/hicolor/scalable/apps/org.siriusos.Alcor.svg
%{_datadir}/icons/hicolor/256x256/apps/org.siriusos.Alcor.png
%{_datadir}/metainfo/org.siriusos.Alcor.metainfo.xml
%license LICENSE
%doc README.md

%changelog
* Wed Dec 30 2026 Jonathon P <jonathon@sirius-os> - 0.5.2-1
- Add the initial COPR RPM for Wolf-OS.
- Use the system FFmpeg/FFprobe and yt-dlp packages instead of bundled static
  binaries.
