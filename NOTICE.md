# XMindWorks Statical 1.2.0

An independent, native, open-source AutoCAD add-in for structural drafting, architectural-to-structural conversion, full drawing DXF, and ETABS geometry DXF — part of the XMindWorks engineering suite.

Derived from the XMindWorks / eXtreme Detailing upstream codebase, which includes OpenCADStudio and its dependencies. This repository contains the modified AutoCAD C#/.NET add-in, ribbon and property palette UI, isolated `SB*` command namespace (23 commands including direct `Convert` and `Labels` tools), native Rust interface, engine sources, build scripts, and automated tests.

The project is licensed under the GNU General Public License version 3 (see `LICENSE`). The vendored codec, graph, and kernel manifests identify MPL-2.0, and the constraints library identifies LGPL-2.1-or-later. Consult the included `ThirdParty/Dependency-notices.txt`, dependency manifests, and `Cargo.lock` for exact component versions and licenses. Autodesk runtime libraries are supplied by the host AutoCAD installation and are not distributed in this repository or package. No CSI ETABS installation or API library is required to draw or export DXF files.

This tool is for structural drafting and geometry preparation. Always verify drawing units, layers, member connectivity, and export warnings before using exported geometry in an engineering analysis model. A written DXF is not a completed structural analysis or an approved structural design.
