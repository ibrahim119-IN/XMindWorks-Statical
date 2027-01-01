# XMindWorks Statical 1.2.0 — Developer & Build Notes

## Scope and boundaries

This source tree is independent of the eXtreme Detailing checkout. The AutoCAD commands and UI live under `autocad/`. The standalone installer embeds a completed bundle. The build does not require an installed eXtreme Detailing bundle or a CSI SDK.

| Component | Role |
| --- | --- |
| `StaticalBuilder/ToolCommands.cs` | User commands for elements, direct architectural conversion (`SBCONVERTCOL`/`BEAM`/`SLAB`/`OPEN`), slab level, column grouping and foundations. |
| `StaticalBuilder/CommandCatalog.cs` | Public `SB*` command names (23 commands) mapped to native engine commands. `SBSTRAP` presets `Strap` on `BEAM`; `SBCONVERT*` presets `Convert` and supports Pick-First selection; `SBLABELS`/`SBLABELUNITS`/`SBNUMBER` expose automatic beam/element labels, `mm`/`cm`/`m` units, and mark renumbering. |
| `StaticalBuilder/DrawingBridge.cs` | Temporary snapshots, transactions and handle translation for edits. |
| `StaticalBuilder/Companion.cs` | Observes loaded assemblies. When the legacy product is present, it leaves passive edit tracking to that product. No call to a legacy command is required. |
| `StaticalBuilder/DxfCommands.cs` | Full database export uses AutoCAD DxfOut directly. The ETABS exporter uses the existing model reader and geometry rules. |
| `StaticalBuilder/DxfFiles.cs` | Shared file-name checks, staging, completeness check, publication and cancellation protection. |
| `StaticalBuilder.UI/BuilderTools.cs` | Four ribbon panels (`Elements`, `Foundations`, `Properties`, `DXF export`), including the `Convert ▼` split dropdown (18 command entries), tooltips and dark/light vector icons. |
| `StaticalBuilder.UI/UiApplication.cs` | Ribbon life cycle, theme and document changes, pick-first selection and the property palette. |
| `engine/crates/statical_builder_core/` | Native interface version 1. Twelve `sb_acad_*` entry points. This DLL has a different identity and exported symbol names from the old add-in. |
| `engine/src/modules/structure/` | Drawing tools, bases, grouping and structural geometry updates. |
| `engine/src/structural/` | Shared records, dimensions, geometry rules, connectivity and ETABS DXF. |

The Rust workspace still includes the upstream CAD library, codec, graph, kernel and unexposed modules needed to build the shared engine. It is not a second installable detailing add-in. The lone historical C# data reader in engine/plugins is a text fixture for an upstream test and is never compiled or installed. XData and XRecord application names such as TYREX_STRUCT stay unchanged for drawing compatibility. No original managed DLL, native DLL, ribbon ID, command group, palette GUID or installer product code is reused.

The full DXF preserves drawing units, graphics, blocks, annotations and supported records. External references remain references. The ETABS DXF is a new drawing in metres and intentionally skips footing objects. ETABS DXF can be written along with warnings. Treat these as geometry feedback. Neither export launches ETABS or supplies analysis results.

## Building

Windows x64. Use Rust 1.95.0 and its C/C++ toolchain, .NET SDK 10, .NET Framework 4.8 targeting pack, .NET Desktop 8 and 10 reference packs and a NuGet source. AutoCAD 2018 through 2024 are built using AutoCAD.NET 22.0.0, 23.0.0 and 24.0.0 respectively. R25 and R26 require accoremgd.dll, acdbmgd.dll, acmgd.dll and AdWindows.dll from the matching AutoCAD release. Keep Autodesk runtime files outside the shipped folder.

Use a short, space-free build path when using a GNU toolchain. PowerShell example from the project root.

```powershell
./Build.ps1 -AcadR25Dir 'C:\Program Files\Autodesk\AutoCAD 2025' -AcadR26Dir 'C:\Program Files\Autodesk\AutoCAD 2027'
```

Set `-OutputDirectory` to an empty destination or omit it for a new dated folder under out. `-RustDll` can supply an already-built native core. `-ManagedRoot` can point to prepared .NET artifacts with R22 through R26 subfolders, each using dotnet's artifacts-path layout. The script builds or stages each target separately, runs the catalog and bundle checks, packages the bundle and embeds the payload in the installer. Do not distribute files from the intermediate bin folders as a bundle.

The shipped native build uses Windows GNU with Rust 1.95.0, GCC 16.2, release optimization level 2, 32 codegen units and a static C++ library search path. The environment used here had spaces in the compiler path. The temporary GCC endfile spec resolved its manifest object as one filename and a short path was used for compiler scratch. These are build-machine accommodations. The engine source and Cargo.lock contain no absolute paths to those tools. The release build uses the locked dependency revisions. Inspect imports and load the final bundle on a clean machine when changing toolchains.

## Tests

```powershell
Push-Location engine
cargo test --locked --release -p statical_builder_core --lib -- --test-threads=2
Pop-Location
dotnet run --project tests/BuilderChecks -c Release -- 'C:\Build\StaticalBuilder.bundle'
dotnet run --project tests/RibbonPreview -c Release -- 'C:\Build\StaticalBuilder.bundle\Contents\R26' 'C:\Build\preview'
dotnet run --project tests/RibbonIntegration -c Release -- 'C:\Build\StaticalBuilder.bundle\Contents\R26' 'C:\Program Files\Autodesk\AutoCAD 2027'
python -B tests/native_smoke.py --dll 'C:\Build\StaticalBuilder.bundle\Contents\statical_builder_core.dll' --out 'C:\Build\native-trial'
./tests/VerifySetup.ps1 -Setup 'C:\Build\StaticalBuilder-Setup.exe' -TestDirectory 'C:\Build\new-trial'
python tests/host_smoke.py --bundle 'C:\Build\new-trial\StaticalBuilder.bundle' --out 'C:\Build\new-host-trial'
```

The ribbon integration test instantiates Autodesk.Windows.RibbonControl outside the AutoCAD process. It checks two calls to the tab builder, panel and button counts, command tooltips, handler assignment and the theme change. It never sends commands to an open user document. The preview uses the actual WPF assembly to draw a quick reference card.

The native smoke test uses synthetic DXFs produced by the earlier release of eXtreme Detailing. It compares exported layer names, points, line endpoints, closed polylines and lengths in metres in addition to checking the command sessions. These small drawings are not construction details.

For the full host trial compile tests/CadReadback for R26, then pass its DLL using `--readback` to host_smoke.py. The optional `--profile` selects a disposable AutoCAD isolation folder. The helper imports both exports into separate databases and reports their units, entity counts, XData kinds and column centres. Include the coexistence cases after the eleven standard cases when a compatible legacy DLL is available. The readback helper is not included in the installer.

The setup test takes an unused absolute path. It installs, reinstalls, checks refusal when an unrelated file exists, uninstalls and reinstalls in that test folder only. It never uses an AutoCAD discovery folder. The Core Console test requires AutoCAD 2027 and the standard blank acadiso.dwt template. It creates samples in fresh subfolders using an isolated test profile. For coexistence use `--cases legacy-first builder-first` with `--legacy` set to the original R26 command DLL. No test changes a host trust setting.

## Package use

The interactive installer defaults to the current user's Autodesk ApplicationPlugins folder. Run the same installer and choose Remove to uninstall. The explicit `--all-users` option is for an appropriate administrative context and targets Program Files. The `--silent --target <absolute-test-folder>` option is for isolated installation trials. Do not install both the manual package and the installer in different locations. A clean installation is a single folder called StaticalBuilder.bundle.
