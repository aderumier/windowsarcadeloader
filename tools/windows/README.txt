Windows arcade loader for Windows 10/11 x64

  arcade-launcher.exe              the frontend (games list, controls, launch)
  arcade-launcher.exe run <dump>   launch a game from its dump folder or .squashfs image

Requirements:
- SquashFS images (.squashfs): WinFsp 1.10 or later (https://winfsp.dev), used by mount.exe.
- Windows Developer Mode (Settings > System > For developers) when the dumps are on another
  drive than this folder: the run directories link the game files (file symbolic links).
- The runtimes a game needs (Visual C++, DirectX June 2010, .NET), installed on the PC: the
  launcher lists them when it starts the game.

Settings: launcher.yaml (this folder), per game: userprofiles/<system>/<game>.yaml.
