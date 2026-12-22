# Packs the binaries and files from the Linux tarball that packaging/linux.sh
# makes. Run packaging/rpm.sh rather than rpmbuild directly: it supplies the
# version and the tarball.
%global debug_package %{nil}
%global _build_id_links none
# The binaries are built and stripped already, so leave them as they are.
%global __os_install_post %{nil}

Name:           biteverything
Version:        %{bit_version}
Release:        1
Summary:        Find files and folders by name as you type
License:        MIT
URL:            https://github.com/lewisjohnvillamor/BitEverything
Source0:        %{bit_tarball}

# The window system and OpenGL libraries are opened while running, so they
# are listed by name here. The C library is found from the binaries.
Requires:       libGL.so.1()(64bit)
Requires:       libEGL.so.1()(64bit)
Requires:       libX11.so.6()(64bit)
Requires:       libXcursor.so.1()(64bit)
Requires:       libXi.so.6()(64bit)
Requires:       libXrandr.so.2()(64bit)
Requires:       libxkbcommon.so.0()(64bit)
Requires:       libxkbcommon-x11.so.0()(64bit)
Requires:       xdg-utils
Recommends:     xdg-desktop-portal
Suggests:       tesseract

%description
BitEverything searches the names of files and folders in the locations
you choose and shows results as you type. Its index lives in memory, is
saved between launches and stays up to date while the app runs.

Searches take filters for extension, size, date and path, a pattern with
regex:, and text inside files with content:. A quick search window opens
with biteverything --quick, and the bite command searches the same index
from a terminal or a script.

It makes no internet connections and has no accounts or telemetry.

%prep
%setup -q -c -T
tar -xzf %{bit_tarball}

%build

%install
mkdir -p %{buildroot}%{_prefix}
cp -a bin share %{buildroot}%{_prefix}/
# The Debian copyright file is the license, so it moves to the license folder.
mkdir -p %{buildroot}%{_licensedir}/%{name}
mv %{buildroot}%{_docdir}/%{name}/copyright %{buildroot}%{_licensedir}/%{name}/LICENSE
mv %{buildroot}%{_docdir}/%{name}/Inter-OFL.txt %{buildroot}%{_licensedir}/%{name}/

%files
%license %{_licensedir}/%{name}
%{_bindir}/biteverything
%{_bindir}/bite
%{_datadir}/applications/biteverything.desktop
%{_datadir}/metainfo/io.github.lewisjohnvillamor.BitEverything.metainfo.xml
%{_datadir}/icons/hicolor/*/apps/biteverything.*
%{_mandir}/man1/biteverything.1*
%{_mandir}/man1/bite.1*
%{_docdir}/%{name}
