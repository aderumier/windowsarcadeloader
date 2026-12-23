Windows arcade loader for Windows 10/11 x64

  arcade-loader.exe              the frontend (games list, controls, launch)
  arcade-loader.exe run <dump>   launch a game from its dump folder or .squashfs image

Requirements:
- SquashFS images (.squashfs): WinFsp 1.10 or later (https://winfsp.dev), used by mount.exe.
- Optional: Windows Developer Mode (Settings > System > For developers), for dump folders on
  another drive than this folder: their files are then linked into the run directories (file
  symbolic links); without it small files are copied and the large ones opened from the dump.
  (.squashfs images need nothing: the games run in the mounted image.)
- The runtimes a game needs (Visual C++, DirectX June 2010, .NET), installed on the PC: the
  launcher lists them when it starts the game.
- The loader's own runtimes (DirectX June 2010 DLLs, XACT, XInput, Visual C++ 2003-2013, LAV
  Filters, OpenAL, DirectPlay, .NET 1.1) in runtimes\: downloaded at the first start, or
  already there in the full package (open-arcade-loader-win64-full.zip, for offline PCs).

Settings: launcher.yaml (this folder), per game: userprofiles/<system>/<game>.yaml.
