from __future__ import annotations

import json
import logging
import os
from pathlib import Path
from typing import TYPE_CHECKING, Final

from configgen import Command
from configgen.batoceraPaths import BATOCERA_ES_DIR, CONFIGS, USER_DECORATIONS, USER_ES_DIR, configure_emulator, mkdir_if_not_exists
from configgen.controller import Controller, generate_sdl_game_controller_config
from configgen.input import Input
from configgen.generators.Generator import Generator
from configgen.utils.gamescope import gamescope_args

if TYPE_CHECKING:
    from configgen.types import HotkeysContext

_logger = logging.getLogger(__name__)

# The Open Arcade loader: the Windows arcade loader and the Linux loader behind one launcher.
# arcade-loader runs each game as its dump says: a Windows game (Taito Type X / X2,
# NESiCAxLive, ...: <gameid>.windowsloader) in Wine with its system's I/O emulated, a Linux
# game (Lindbergh, Raw Thrills, IGS, Namco N2 / ES1, Global VR, Gaelco...: <gameid>.linuxloader,
# the ELF's path) through the Linux loader in TCP input mode. Either way the launcher reads the
# pads, keyboards, wheels and guns itself (SDL and evdev) as the game's profile says
# (systemprofiles/<system>/<gameid>.yaml) and sends the game its virtual arcade sticks; the
# loaders read no device.
#
# The rom is a game dump directory holding its dump file, or the dump packed as a .squashfs
# image: configgen mounts it and hands the mounted directory; writesToRom() gives it a
# writable overlay kept in /userdata/saves/<system>/<image name>.
#
# The ES options are written as an extra profile layer (--profile), merged over the game's
# profile: only the options set in ES, so a game's own setting stays unless the user picks
# another.
#
# GAMESCOPE options: the launcher starts gamescope around the game (its inputs and force
# feedback stay outside), so configgen does not wrap the command (gamescope.py
# SELF_GAMESCOPE); they go in the layer's gamescope: settings, over the game profile's.
#
# Layout of the emulator directory:
#   arcade-loader, payloads/ (wal_*.dll, wal-loader.exe), systemprofiles/, linuxloader/
#   (linuxloader, linuxloader.so, linuxloader64, ...), launcher.yaml (machine settings:
#   runners_dir, payloads_dir, the Linux loader's library path), wine-prefix/ (the prefixes
#   and their archives), userprofiles/
# The Wine runner (GE-Proton with the loader's hotfixes) is in /userdata/system/wine/custom.
#
# The GUI (applications menu, arcade-loader-gui) comes through here too, with the rom
# "config": SDL then gets the pads' ES mappings as in games.

WAL_DIR: Final = Path('/userdata/system/rgs/emulators/openarcadeloader')
WAL_CONFIG: Final = CONFIGS / 'openarcadeloader'


_GAMESCOPE_SWITCHES: Final = {'gamescope_hdr', 'gamescope_hdr_itm_enabled'}


def _es_pads() -> list[Controller]:
    # outside a game ES passes no -pX controllers: every pad configured in ES (user file first)
    import xml.etree.ElementTree as ET

    pads: dict[str, Controller] = {}
    for conffile in (USER_ES_DIR / 'es_input.cfg', BATOCERA_ES_DIR / 'es_input.cfg'):
        if not conffile.exists():
            continue
        for element in ET.parse(conffile).getroot().iterfind('./inputConfig[@type="joystick"]'):
            guid = element.get('deviceGUID') or ''
            name = element.get('deviceName') or ''
            if not guid or guid in pads:
                continue
            pads[guid] = Controller(
                name=name, type='joystick', guid=guid, player_number=len(pads) + 1, index=len(pads),
                real_name=name, device_path='', button_count=0, hat_count=0, axis_count=0,
                inputs_=Input.from_parent_element(element),
            )
    return list(pads.values())


def _player_pads(controllers) -> str:
    # ES's player order (P1 first) by evdev node: the launcher gives the players in it, under
    # the GUI's priority list (userprofiles/players.yaml)
    return ';'.join(c.device_path for c in controllers if c.device_path)


def _custom_bezel(system, rom) -> Path | None:
    # The user's own bezel for this game: /userdata/decorations/<set>/games/<system>/<rom>.png,
    # else .../games/<rom>.png (Batocera's game bezel names). <set>: ES's DECORATION setting,
    # unset: any set holding one; "none": no custom bezel. The system and default bezels are
    # not used: a game's picture is its own shape (4:3, 16:9, portrait...).
    bezel = system.config.get('bezel')
    if bezel == 'none':
        return None
    # a dump directory, or the mounted image (/var/run/squashfs/<image name>)
    name = Path(rom).name if Path(rom).is_dir() else Path(rom).stem
    if bezel:
        sets = [USER_DECORATIONS / bezel]
    elif USER_DECORATIONS.is_dir():
        sets = sorted(d for d in USER_DECORATIONS.iterdir() if d.is_dir())
    else:
        sets = []
    for directory in sets:
        for png in (directory / 'games' / system.name / f'{name}.png', directory / 'games' / f'{name}.png'):
            if png.is_file():
                return png
    return None


def _yaml_scalar(value: str | bool) -> str:
    if isinstance(value, bool):
        return 'true' if value else 'false'
    return f'"{value}"'


class OpenArcadeLoaderGenerator(Generator):

    def getHotkeysContext(self) -> HotkeysContext:
        # Exit: the launcher stops the game and quits on SIGTERM. Coin: P1 coin (key 5).
        return {
            'name': 'openarcadeloader',
            'keys': {'exit': '/bin/pkill -TERM -x arcade-loader', 'coin': 'KEY_5'},
        }

    def writesToRom(self, config) -> bool:
        return True

    # Gun games: the payload draws the Sinden frame itself (WAL_SINDEN_BORDER), so configgen
    # draws neither its gun border overlay nor a MangoHUD bezel; a custom bezel (--bezel) is
    # drawn by the payload too. Read after generate().
    _guns_borders_internal = False
    _bezel_internal = False

    def supportsInternalBezels(self) -> bool:
        return self._guns_borders_internal or self._bezel_internal

    def generate(self, system, rom, playersControllers, metadata, guns, wheels, gameResolution):
        if configure_emulator(rom):
            os.chdir(WAL_DIR)
            return Command.Command(
                array=[str(WAL_DIR / 'arcade-loader'), 'gui', '--root', str(WAL_DIR)],
                env={
                    'SDL_GAMECONTROLLERCONFIG': generate_sdl_game_controller_config(playersControllers or _es_pads()),
                    'SDL_JOYSTICK_HIDAPI': '0',
                    'WAL_PLAYER_PADS': _player_pads(playersControllers or []),
                },
            )

        mkdir_if_not_exists(WAL_CONFIG)
        self._guns_borders_internal = bool(getattr(system.config, 'use_guns', False))

        # ES options -> profile keys (top level or under input:), set ones only.
        top: dict[str, str] = {}
        # Batocera quits the game itself (hotkey + start: the hotkeys context's exit), no
        # internal pad combo (back + start: coin + start on arcade panels with coin on select)
        input_keys: dict[str, str] = {'exit_combo': '[]'}
        reshade = system.config.get('wal_reshade')
        if reshade in ('0', '1'):
            # rotation / bezel of the dumps that ship a ReShade setup (vertical games)
            top['reshade'] = _yaml_scalar(reshade == '1')
        renderer = system.config.get('wal_renderer')
        if renderer in ('dxvk', 'wined3d'):
            top['dxvk'] = _yaml_scalar(renderer == 'dxvk')
        mouse_guns = system.config.get('wal_mouse_guns')
        if mouse_guns in ('0', '1'):
            input_keys['guns_mouse'] = _yaml_scalar(mouse_guns == '1')
        env_keys: dict[str, str] = {}
        # Native Sinden frame: Batocera's system/game border settings, with an explicit
        # loader override when chosen. Auto still gates activation on the game's gun profile.
        border_mode = system.config.get('bordersmode') or 'auto'
        if border_mode == 'auto':
            border_mode = system.config.get('controllers.guns.bordersmode') or 'auto'
        border = {'hidden': '0', 'force': '1'}.get(border_mode, 'auto')
        override = system.config.get('wal_sinden_border')
        if override in ('auto', '0', '1'):
            border = override
        env_keys['WAL_SINDEN_BORDER'] = json.dumps(border)
        env_keys['WAL_SINDEN_BORDER_SIZE'] = json.dumps(str(system.config.get('wal_sinden_border_size') or system.config.get('controllers.guns.borderssize') or 'medium'))
        env_keys['WAL_SINDEN_BORDER_COLOR'] = json.dumps(str(system.config.get('wal_sinden_border_color') or system.config.get('controllers.guns.borderscolor') or 'white'))
        # The frontend knows virtual Sinden devices too; sysfs detection remains the fallback.
        env_keys['WAL_SINDEN_DETECTED'] = json.dumps('1' if any(g.needs_borders for g in guns) else '0')
        keep_aspect = system.config.get('keep_aspect_ratio')
        if keep_aspect in ('on', 'off'):
            # games whose picture the payload scales to the screen (Gashaaaan)
            env_keys['WAL_KEEP_ASPECT_RATIO'] = _yaml_scalar('1' if keep_aspect == 'on' else '0')
        # the payload's pixel shaders where it scales the picture to the screen: the scaling,
        # then the shader
        scaling = system.config.get('wal_scaling')
        if scaling in ('0', 'fsr', 'sharp'):
            env_keys['WAL_SCALING'] = json.dumps(scaling)
        shader = system.config.get('wal_shader')
        if shader in ('0', 'crt', 'crt-curved', 'scanlines'):
            env_keys['WAL_SHADER'] = json.dumps(shader)
        sharpness = system.config.get('wal_fsr_sharpness')
        if sharpness in ('0', '25', '50', '80', '100'):
            env_keys['WAL_FSR_SHARPNESS'] = json.dumps(sharpness)
        crt_lines = system.config.get('wal_crt_lines')
        if crt_lines in ('auto', '224', '240', '288', '360', '480', '540'):
            env_keys['WAL_CRT_LINES'] = json.dumps(crt_lines)
        crosshair = system.config.get('wal_crosshair')
        if crosshair in ('0', '1'):
            # the common crosshair option of the games able to show crosshairs
            env_keys['WAL_CROSSHAIR'] = _yaml_scalar(crosshair)
        freeplay = system.config.get('wal_freeplay')
        if freeplay in ('0', '1'):
            # the common free play option (the loader's default: on)
            env_keys['WAL_FREEPLAY'] = _yaml_scalar(freeplay)
        splitscreen = system.config.get('wal_splitscreen')
        if splitscreen in ('off', 'vertical', 'horizontal', 'monitors', 'overlay'):
            # two linked instances, for the games whose profile can run split screen
            env_keys['WAL_SPLITSCREEN'] = json.dumps(splitscreen)
        players = system.config.get('wal_splitscreen_players')
        if players in ('1', '2', '3', '4'):
            env_keys['WAL_SPLITSCREEN_PLAYERS'] = json.dumps(players)
        keyboard = system.config.get('wal_keyboard')
        if keyboard in ('0', '1'):
            input_keys['keyboard_enabled'] = _yaml_scalar(keyboard == '1')

        gamescope_keys: dict[str, str] = {}
        gamescope = system.config.get('gamescope')
        # any GAMESCOPE option set turns it on (unless ENABLE is set to Off)
        def gamescope_option_set(key: str) -> bool:
            value = str(system.config.get(key) or '')
            # switches (HDR...) set to Off do not count
            return value != '' and not (key in _GAMESCOPE_SWITCHES and value == '0')

        if gamescope != '0' and any(k.startswith('gamescope_') and gamescope_option_set(k) for k in system.config.keys()):
            gamescope = '1'
        if gamescope in ('0', '1'):
            gamescope_keys['enabled'] = _yaml_scalar(gamescope == '1')
        if gamescope == '1':
            nested = system.config.get('gamescope_nested_resolution')
            if nested:
                width, _, height = nested.partition('x')
                gamescope_keys['width'] = str(int(width))
                gamescope_keys['height'] = str(int(height))
            # a JSON list is a YAML flow sequence
            gamescope_keys['args'] = json.dumps(gamescope_args(system, gameResolution, nested=False))

        lines = [f'{key}: {value}' for key, value in top.items()]
        if input_keys:
            lines.append('input:')
            lines.extend(f'  {key}: {value}' for key, value in input_keys.items())
        if env_keys:
            lines.append('env:')
            lines.extend(f'  {key}: {value}' for key, value in env_keys.items())
        if gamescope_keys:
            lines.append('gamescope:')
            lines.extend(f'  {key}: {value}' for key, value in gamescope_keys.items())
        layer = WAL_CONFIG / 'es-options.yaml'
        layer.write_text('\n'.join(lines) + '\n')
        _logger.debug('openarcadeloader options %s:\n%s', layer, '\n'.join(lines))

        command = [str(WAL_DIR / 'arcade-loader'), 'run', str(rom), '--root', str(WAL_DIR), '--profile', str(layer)]
        # BEZEL off: black around the picture (no profile bezel, no custom one)
        no_bezel = system.config.get('wal_bezel') == '0'
        bezel = None if no_bezel else _custom_bezel(system, rom)
        self._bezel_internal = no_bezel or bezel is not None
        if no_bezel:
            command.append('--no-bezel')
        elif bezel is not None:
            _logger.debug('openarcadeloader custom bezel %s', bezel)
            command += ['--bezel', str(bezel)]
        os.chdir(WAL_DIR)
        return Command.Command(
            array=command,
            env={
                'SDL_GAMECONTROLLERCONFIG': generate_sdl_game_controller_config(playersControllers),
                'SDL_JOYSTICK_HIDAPI': '0',
                'WAL_PLAYER_PADS': _player_pads(playersControllers),
            },
        )
