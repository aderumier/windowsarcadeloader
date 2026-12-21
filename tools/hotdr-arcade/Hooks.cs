// The game's methods given our prefixes / postfixes (Detour.Hook), and what they do: the
// arcade game's flow (start, join, continue, game over), its settings and its screens.
//
// A hook's parameters: the game method's (the instance first), then the frame of its saved
// arguments (prefixes: Arg) or the original's result (postfixes). Each catches its exceptions.
using System;
using System.IO;
using System.Runtime.InteropServices;

namespace WAL.HotdArcade
{
    public static class Hooks
    {
        private const long Run = Detour.Run;
        private static string saveDir, saveFile;
        // HD_Player.OnGameOver's 3 s map animation done (the game over screen then closes)
        private static bool gameOverShown;
        private static float blinkClock;
        private static readonly object[] playerTexts = new object[2];

        // The address of a hooked method's argument `index` (the instance 0) in a prefix's frame:
        // rewriting it changes what the original gets.
        private static IntPtr Arg(IntPtr frame, int index)
        {
            return index < 4 ? new IntPtr(frame.ToInt64() - 8 * (index + 1)) : new IntPtr(frame.ToInt64() + 0x30 + 8 * (index - 4));
        }

        private static void Fail(string hook, Exception e)
        {
            Detour.Log(hook + ": " + e);
        }

        private static Type Type(string name)
        {
            return Game.T(name);
        }

        public static object GamePlayer(int i)
        {
            Type t = Type("HD_Player");
            if (t == null)
                return null;
            object p = Game.Get(null, i == 0 ? "Player1" : "Player2", t);
            return Game.Alive(p) ? p : null;
        }

        private static int PlayerIndex(object hdPlayer)
        {
            return Convert.ToInt32(Game.Get(hdPlayer, "ThisPlayer"));
        }

        private static bool Up(int player)
        {
            object m = Game.Get(null, "Instance", Type("HD_PlayerCombatManager"));
            if (!Game.Alive(m))
                return false;
            return Convert.ToInt32(Game.Call(m, "GetPlayerState", Enum.ToObject(Type("PlayerType"), player))) == 1;
        }

        private static bool CutsceneActive()
        {
            return Game.Get<bool>(null, "IsCutsceneActive", Type("HD_Cutscene"));
        }

        internal static void Install()
        {
            Type h = typeof(Hooks);
            string app = "MegaPixel.ApplicationManagement.MP_ApplicationManager";
            Detour.Hook(app, "Update", 0, h, "TickPrefix");
            Detour.Hook(app, "onLoadingDataFinished", 0, h, "SettingsPrefix");
            Detour.Hook(app, "SetCurrentInputDevice", 2, h, "InputDevicePrefix");
            Detour.Hook("MegaPixel.SaveLoadSystem.MP_SaveLoad", "get_PathToSaveDataDirectoryInMyDocs", 0, h, "SaveDirPrefix");
            Detour.Hook("MegaPixel.SaveLoadSystem.MP_SaveLoad", "get_FullPathToPersistentSaveData", 0, h, "SaveFilePrefix");
            Detour.Hook("HD_GameManager", "OnApplicationFocus", 1, h, "Skip1");
            Detour.Hook("HD_GameManager", "set_CurrentDifficultyLevel", 1, h, null, "DifficultyPostfix");
            Detour.Hook("HD_AchievementHandler", "unlockAchievement", 1, h, "Skip1");
            Detour.Hook("MP_ControllerDisconnectedPopup", "UpdatePopupState", 0, h, "PopupPrefix");
            Detour.Hook("MP_Button", "OnSelect", 1, h, "Skip1");
            Detour.Hook("MegaPixel.ApplicationManagement.MP_CursorSetterModule", "changeCursorLockMode", 1, h, "CursorLockPrefix");
            Detour.Hook("MegaPixel.ApplicationManagement.MP_CursorSetterModule", "changeCursorVisibility", 1, h, "CursorVisiblePrefix");
            Detour.Hook("MP_Menu", "setHintsEnabled", 1, h, "HintsPrefix");
            Detour.Hook("MP_GameplayTipsManager", "updateVisualizersAndText", 0, h, null, "TipsPostfix");
            Detour.Hook("MP_MusicManager", "PlayMusic", 2, h, "MusicPrefix");
            Detour.Hook("MP_MusicManager", "PlayAdditionalMusic", 2, h, "AdditionalMusicPrefix");
            Detour.Hook("HD_BloodSetup", "GetBloodColor", 1, h, "BloodPrefix");

            // the game
            Detour.Hook("HD_InputManager", "handleControlInputsOfPlayer", 2, h, "ControlInputsPrefix");
            Detour.Hook("HD_InputManager", "handleSendingInput", 2, h, "SendingInputPrefix");
            Detour.Hook("HD_Player", "CanPlayerUseContinationToken", 0, h, "True0");
            Detour.Hook("HD_Player", "revive", 0, h, null, "RevivePostfix");
            Detour.Hook("HD_PlayerCombatManager", "handlePlayerStateChange", 3, h, "PlayerStatePrefix");
            Detour.Hook("HD_PlaythroughStateData", "DecreasePlayerContinues", 1, h, "Skip1");
            Detour.Hook("HD_PlaythroughStateData", "IncreasePlayerContinues", 1, h, "Skip1");
            Detour.Hook("HD_PlaythroughStateData", "ResetDataWhenStartingNewGame", 4, h, null, "NewGamePostfix");
            Detour.Hook("HD_PlaythroughStateData+PlayerData", "SetDefault", 3, h, "PlayerDefaultsPrefix");
            Detour.Hook("HD_Health", "IncreaseHealth", 1, h, "IncreaseHealthPrefix");
            Detour.Hook("HD_EnemyHealth", "getNewHealthPoints", 0, h, "EnemyHealthPrefix");
            Detour.Hook("HD_ReadyCheckPanel", "listenForConventionalInput", 3, h, "ReadyPrefix");
            Detour.Hook("HD_WeaponHolder", "FireWeapon", 1, h, "FirePrefix");
            Detour.Hook("HD_PlayerHealth", "onBeforeDamageTaken", 2, h, "DamagePrefix");
            Detour.Hook("HD_Crosshair", "ResetToCenter", 1, h, "Skip1");
            Detour.Hook("HD_Crosshair", "MovePositionRaw", 1, h, "CrosshairMovePrefix");
            Detour.Hook("HD_NewGameMenu", "startNewGame", 2, h, "StartNewGamePrefix");
            Detour.Hook("HD_EndingManager", "returnToMainMenu", 0, h, "EndingPrefix");

            // continues and game over
            Detour.Hook("HD_DeathScreenManager", "Start", 0, h, "DeathScreensStartPrefix");
            Detour.Hook("HD_DeathScreenManager", "Update", 0, h, null, "DeathScreensUpdatePostfix");
            Detour.Hook("HD_DeathScreenManager", "updateElementsActiveStates", 0, h, "DeathScreensStatesPrefix");
            Detour.Hook("HD_PlayerDeathScreen", "RedrawElement", 0, h, null, "DeathScreenRedrawPostfix");
            Detour.Hook("HD_PlayerDeathScreen", "SetActive", 1, h, "DeathScreenActivePrefix");
            Detour.Hook("HD_GameOverMenu", "Update", 0, h, "GameOverUpdatePrefix");
            Detour.Hook("HD_GameOverMenu", "handlePlayerInputs", 1, h, "GameOverInputsPrefix");
            Detour.Hook("HD_GameOverMapManager", "StopUpdatingPlayerPath", 0, h, null, "GameOverMapPostfix");

            // cutscenes: start skips
            Detour.Hook("HD_CutsceneInputManager", "handleInputs", 2, h, "CutsceneInputsPrefix");
            Detour.Hook("HD_SkipController", "Update", 0, h, "SkipControllerPrefix");
            Detour.Hook("HD_SkipView", "Awake", 0, h, null, "SkipViewAwakePostfix");
            Detour.Hook("HD_SkipView", "OnEnable", 0, h, "Skip0");
            Detour.Hook("HD_SkipView", "updateSkipHintText", 0, h, "SkipHintPrefix");
            Detour.Hook("HD_CutsceneUI", "Awake", 0, h, null, "CutsceneUIAwakePostfix");
            Detour.Hook("HD_CutsceneUI", "updateSkipHintText", 0, h, "CutsceneHintPrefix");
            Detour.Hook("HD_CutsceneUI", "disableAllUIElements", 0, h, "CutsceneUIDisablePrefix");
            Detour.Hook("HD_CutsceneUI", "displayHoldTexts", 0, h, "CutsceneHoldTextsPrefix");
            Detour.Hook("HD_CutsceneUI", "Update", 0, h, "CutsceneUIUpdatePrefix");

            // the players' screen texts
            Detour.Hook("HD_PlayerUI", "Awake", 0, h, "PlayerUIAwakePrefix");
            Detour.Hook("HD_PlayerUI", "setScoreDisplayUIActive", 1, h, "ScoreDisplayPrefix");
            Detour.Hook("HD_PlayerUI", "updateWeaponText", 1, h, "WeaponTextPrefix");
            Detour.Hook("HD_PlayerUI", "onHealthChange", 2, h, "PlayerUIHealthPrefix");

            Screens.Install();
        }

        // ---- every frame

        private static long TickPrefix(object self, IntPtr frame)
        {
            try
            {
                Arcade.Tick();
                float dt = U.DeltaTime;
                blinkClock += dt;
                // the players' texts: blinking once a second
                float alpha = ((int)blinkClock & 1) == 0 ? 1f : 0f;
                for (int i = 0; i < 2; i++)
                {
                    if (!Game.Alive(playerTexts[i]))
                        continue;
                    U.SetText(playerTexts[i], Arcade.PlayerText(i));
                    U.SetAlpha(playerTexts[i], alpha);
                }
            }
            catch (Exception e)
            {
                Fail("tick", e);
            }
            return Run;
        }

        // ---- settings

        private static long SettingsPrefix(object self, IntPtr frame)
        {
            try
            {
                object system = Game.Get(null, "Instance", Type("MegaPixel.SaveLoadSystem.MP_PCSaveLoadSystem"));
                object data = Game.Alive(system) ? Game.Get(system, "LoadedData") : null;
                if (data != null)
                    Settings.Apply(data);
            }
            catch (Exception e)
            {
                Fail("settings", e);
            }
            return Run;
        }

        // player 2 on the keyboard: the game's second player without a second pad
        private static long InputDevicePrefix(int player, int device, IntPtr frame)
        {
            if (player == 1)
                Marshal.WriteInt64(Arg(frame, 1), 0);
            return Run;
        }

        // the saves in the game's NVRAM folder
        private static object SaveDirPrefix(IntPtr frame)
        {
            if (saveDir == null)
            {
                saveDir = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "NVRAM");
                try
                {
                    Directory.CreateDirectory(saveDir);
                }
                catch (Exception e)
                {
                    Fail("save folder", e);
                }
            }
            return saveDir;
        }

        private static object SaveFilePrefix(IntPtr frame)
        {
            if (saveFile == null)
                saveFile = Path.Combine((string)SaveDirPrefix(frame), "saveData.sav");
            return saveFile;
        }

        // the damages a player takes: 2 (a torch)
        private static long DifficultyPostfix(object self, object value, long result)
        {
            try
            {
                object level = Game.Get(self, "currentDifficultyLevel");
                if (Game.Alive(level))
                {
                    foreach (string f in new[] { "DefaultDamage", "BossDamage", "ScientistKillDamage", "WeaponDamage" })
                        Game.Set(level, f, 2);
                }
            }
            catch (Exception e)
            {
                Fail("difficulty", e);
            }
            return result;
        }

        private static long PopupPrefix(object self, IntPtr frame)
        {
            try
            {
                Game.Call(self, "setDisabled");
            }
            catch (Exception e)
            {
                Fail("popup", e);
            }
            return 0;
        }

        private static long CursorLockPrefix(object self, int mode, IntPtr frame)
        {
            Marshal.WriteInt64(Arg(frame, 1), 0);
            return Run;
        }

        private static long CursorVisiblePrefix(object self, int visible, IntPtr frame)
        {
            Marshal.WriteInt64(Arg(frame, 1), 0);
            return Run;
        }

        // the menus' button hints off (the tutorial's kept)
        private static long HintsPrefix(object self, int enabled, IntPtr frame)
        {
            try
            {
                Array hints = Game.Get(self, "hintsToEnable") as Array;
                if (hints != null)
                {
                    foreach (object hint in hints)
                    {
                        if (hint.ToString() == "Tutorial")
                            return Run;
                    }
                }
                Marshal.WriteInt64(Arg(frame, 1), 0);
            }
            catch (Exception e)
            {
                Fail("hints", e);
            }
            return Run;
        }

        // the loading screens' tips: LOADING
        private static long TipsPostfix(object self, long result)
        {
            try
            {
                U.SetText(Game.Get(self, "textField"), Texts.Get(Texts.Id.Loading));
            }
            catch (Exception e)
            {
                Fail("tips", e);
            }
            return result;
        }

        private static long MusicPrefix(int music, int reset, IntPtr frame)
        {
            if (music == 8 && !Config.AttractSound)
                Marshal.WriteInt64(Arg(frame, 0), -1);
            return Run;
        }

        private static long AdditionalMusicPrefix(int music, int reset, IntPtr frame)
        {
            if (!Config.AttractSound)
                Marshal.WriteInt64(Arg(frame, 0), -1);
            return Run;
        }

        // GetBloodColor(BloodColor): a Color returned through a hidden buffer (argument 1), the
        // color argument 2
        private static long BloodPrefix(object self, IntPtr buffer, int color, IntPtr frame)
        {
            Marshal.WriteInt64(Arg(frame, 2), Config.GreenBlood ? 1 : 0);
            return Run;
        }

        private static long Skip0(object self, IntPtr frame)
        {
            return 0;
        }

        private static long Skip1(object self, long a, IntPtr frame)
        {
            return 0;
        }

        private static long True0(object self, IntPtr frame)
        {
            return 1;
        }

        // ---- the game

        // no pause; the cutscenes skipped by start
        private static long ControlInputsPrefix(object self, int index, int canSkip, IntPtr frame)
        {
            try
            {
                Type app = Type("MegaPixel.ApplicationManagement.MP_ApplicationManager");
                if (Game.Get<bool>(null, "IsPaused", app))
                    Game.CallStatic(Type("HD_GameManager"), "Resume");
                Type cutscene = Type("HD_Cutscene");
                if (Game.Get<bool>(null, "IsCutsceneActive", cutscene) && (bool)Game.CallStatic(cutscene, "CanSkip"))
                {
                    Array inputs = Game.Get(self, "playerInputs") as Array;
                    object input = inputs == null ? null : inputs.GetValue(index);
                    Game.CallStatic(Type("HD_CutsceneInputManager"), "HandleInputs", Enum.ToObject(Type("PlayerType"), index), input);
                }
            }
            catch (Exception e)
            {
                Fail("control inputs", e);
            }
            return 0;
        }

        // A down player's start: a join or a continue, paid.
        internal static void Join(object hdPlayer, int i)
        {
            if (!Arcade.Pay(i))
                return;
            Game.Call(hdPlayer, "RevivePlayer");
        }

        // the guns: aim, trigger, reload; start joins / continues
        private static long SendingInputPrefix(object self, object hdPlayer, int type, IntPtr frame)
        {
            try
            {
                if (CutsceneActive() || !Game.Get<bool>(null, "PlayersReady", Type("HD_ReadyCheckPanel")))
                    return 0;
                int i = PlayerIndex(hdPlayer);
                if ((bool)Game.Call(hdPlayer, "CanBeRevived") && Arcade.Pressed(i, Button.Start))
                    Join(hdPlayer, i);
                object health = Game.Get(hdPlayer, "HealthScript");
                if (!Game.Alive(health) || Game.Get<bool>(health, "HasDied"))
                    return 0;
                if (Arcade.Pressed(i, Button.Trigger))
                    Game.Call(hdPlayer, "HandleShooting");
                if (Arcade.Pressed(i, Button.Reload))
                    Game.Call(hdPlayer, "HandleReloading");
                Game.Call(hdPlayer, "HandleAiming", U.V2(Arcade.Players[i].X, Arcade.Players[i].Y));
            }
            catch (Exception e)
            {
                Fail("inputs", e);
            }
            return 0;
        }

        private static long RevivePostfix(object self, long result)
        {
            try
            {
                int i = PlayerIndex(self);
                Game.Call(Game.Get(self, "HealthScript"), "SetHealth", Health(Config.Lives));
                Arcade.Players[i].Waiting = false;
                Arcade.Players[i].StopCountdown();
                U.Sound("event:/UI/UI_pistolShot");
            }
            catch (Exception e)
            {
                Fail("revive", e);
            }
            return result;
        }

        // The game's health of `lives` (the profile's values as the game counts them).
        private static int Health(int lives)
        {
            return lives;
        }

        // a player not in the game stays down
        private static long PlayerStatePrefix(object self, int type, IntPtr state, object health, IntPtr frame)
        {
            try
            {
                if (Arcade.Players[type].Waiting)
                {
                    Marshal.WriteInt32(state, 0);
                    Game.Set(health, "HealthCurrent", 0);
                }
            }
            catch (Exception e)
            {
                Fail("player state", e);
            }
            return Run;
        }

        private static long NewGamePostfix(object self, int mode, int score, int multiplayer, int difficulty, long result)
        {
            try
            {
                Game.Set(self, "IsMultiplayer", true);
                Game.Set(self, "WasMultiplayerEnabled", true);
                Game.CallStatic(Type("MegaPixel.SaveLoadSystem.MP_SaveLoad"), "Save", self, null, true, 1f);
            }
            catch (Exception e)
            {
                Fail("new game", e);
            }
            return result;
        }

        // the lives at start, no continue tokens
        private static long PlayerDefaultsPrefix(IntPtr self, int character, int lives, int continues, IntPtr frame)
        {
            Marshal.WriteInt64(Arg(frame, 2), Health(Config.Lives));
            Marshal.WriteInt64(Arg(frame, 3), 0);
            return Run;
        }

        // the players' health capped
        private static long IncreaseHealthPrefix(object self, int value, IntPtr frame)
        {
            try
            {
                if (self.GetType().Name == "HD_PlayerHealth" && Game.Get<int>(self, "HealthCurrent") >= Health(Config.MaxLives))
                    Marshal.WriteInt64(Arg(frame, 1), 0);
            }
            catch (Exception e)
            {
                Fail("health", e);
            }
            return Run;
        }

        // the enemies' health: the multiplayer's only with both players in
        private static long EnemyHealthPrefix(object self, IntPtr frame)
        {
            try
            {
                object manager = Game.Get(null, "Instance", Type("HD_GameManager"));
                object level = Game.Get(manager, "CurrentDifficultyLevel");
                float multiplier = Game.Get<float>(level, "EnemyLifeMultiplier");
                float players = 1f;
                object state = Game.Get(null, "PlaythroughState", Type("HD_SaveDataHandler"));
                if (Game.Get<bool>(state, "IsMultiplayer") && self.GetType().Name != "HD_BossHealth"
                    && !Arcade.Players[0].Waiting && !Arcade.Players[1].Waiting)
                    players = Game.Get<float>(null, "MULTIPLAYER_HEALTH_MULTIPLIER", Type("HD_Data"));
                int max = Game.Get<int>(self, "healthMax");
                return Math.Max(1, (int)(max * multiplier * players));
            }
            catch (Exception e)
            {
                Fail("enemy health", e);
                return Run;
            }
        }

        // the ready panel skipped: the waiting players stay down
        private static long ReadyPrefix(object self, IntPtr ready, int player, object text, IntPtr frame)
        {
            try
            {
                if (Arcade.Players[player].Waiting)
                {
                    object hp = GamePlayer(player);
                    if (hp != null)
                    {
                        Game.Call(Game.Get(hp, "HealthScript"), "SetHealth", 0);
                        Arcade.Players[player].StopCountdown();
                        object crosshair = Game.Get(hp, "Crosshair");
                        if (Game.Alive(crosshair))
                            Game.Call(Game.Get(crosshair, "StateController"), "RegisterObjectThatForcesDisabledState", hp);
                    }
                }
                Marshal.WriteByte(ready, 1);
                Game.Call(self, "HidePanel");
            }
            catch (Exception e)
            {
                Fail("ready", e);
            }
            return 0;
        }

        private static long FirePrefix(object self, IntPtr aim, IntPtr frame)
        {
            try
            {
                System.Collections.IList weapons = Game.Get(self, "Weapons") as System.Collections.IList;
                int current = Game.Get<int>(self, "current");
                if (weapons != null && current < weapons.Count && Game.Get<int>(weapons[current], "Ammo") > 0)
                    Arcade.Pulse(Arcade.RecoilOutput + PlayerIndex(Game.Get(self, "Owner")));
            }
            catch (Exception e)
            {
                Fail("fire", e);
            }
            return Run;
        }

        private static long DamagePrefix(object self, object instigator, int damage, IntPtr frame)
        {
            try
            {
                Arcade.Pulse(Arcade.DamageOutput + PlayerIndex(Game.Get(self, "player")));
            }
            catch (Exception e)
            {
                Fail("damage", e);
            }
            return Run;
        }

        // the crosshair at the gun (absolute aim)
        private static long CrosshairMovePrefix(object self, IntPtr translation, IntPtr frame)
        {
            try
            {
                Game.Set(Game.Get(self, "transform"), "position", U.V3(0, 0, 0));
            }
            catch (Exception e)
            {
                Fail("crosshair", e);
            }
            return Run;
        }

        private static long StartNewGamePrefix(object self, int score, int multiplayer, IntPtr frame)
        {
            try
            {
                Game.Set(null, "LOAD_LEVEL_SELECTION", false, Type("HD_Data"));
            }
            catch (Exception e)
            {
                Fail("start new game", e);
            }
            return Run;
        }

        private static long EndingPrefix(object self, IntPtr frame)
        {
            Arcade.Players[0].Waiting = true;
            Arcade.Players[1].Waiting = true;
            return Run;
        }

        // ---- continues and game over

        // Each player's CONTINUE? countdown: the death screen's continue text, alone, centered.
        private static long DeathScreensStartPrefix(object self, IntPtr frame)
        {
            try
            {
                foreach (string field in new[] { "firstPlayerDeathScreen", "secondPlayerDeathScreen" })
                {
                    object screen = Game.Get(self, field);
                    object t = U.Child(screen, "txt_Continue");
                    if (t == null)
                        continue;
                    Game.Call(t, "SetParent", Game.Get(screen, "transform"));
                    object text = U.Get(t, "TMPro.TextMeshProUGUI, Unity.TextMeshPro");
                    if (text == null)
                        continue;
                    Game.Set(text, "autoSizeTextContainer", true);
                    Game.Set(text, "enableAutoSizing", true);
                    Game.Set(text, "fontSizeMax", 120f);
                    Game.Set(text, "fontSize", 120f);
                    Game.Set(text, "fontStyle", Enum.ToObject(Game.T("TMPro.FontStyles, Unity.TextMeshPro"), 1));
                    Game.Set(text, "color", U.Color(1, 1, 1, 1));
                    object rect = U.Get(text, "UnityEngine.RectTransform, UnityEngine.CoreModule");
                    Game.Set(rect, "anchorMin", U.V2(0.5f, 0.5f));
                    Game.Set(rect, "anchorMax", U.V2(0.5f, 0.5f));
                    Game.Set(rect, "anchoredPosition", U.V2(0, 0));
                }
            }
            catch (Exception e)
            {
                Fail("death screens", e);
            }
            return Run;
        }

        // both players down and the game's countdown out: game over
        private static long DeathScreensUpdatePostfix(object self, long result)
        {
            try
            {
                if (Game.Get<bool>(Game.Get(self, "firstPlayerDeathScreen"), "IsActive")
                    && Game.Get<bool>(Game.Get(self, "secondPlayerDeathScreen"), "IsActive")
                    && Arcade.GameCounting && Arcade.GameCountdown <= 0f)
                {
                    Arcade.Players[0].Waiting = true;
                    Arcade.Players[1].Waiting = true;
                    Arcade.GameCounting = false;
                    Arcade.GameCountdown = Config.ContinueSeconds;
                    Delegate over = Game.Get(null, "OnGameOver", Type("HD_Player")) as Delegate;
                    if (over != null)
                        over.DynamicInvoke();
                }
            }
            catch (Exception e)
            {
                Fail("death screens update", e);
            }
            return result;
        }

        // one player down: its countdown; both: the game's, in the middle of the screen
        private static long DeathScreensStatesPrefix(object self, IntPtr frame)
        {
            try
            {
                bool first = Game.Get<bool>(Game.Get(self, "firstPlayerDeathScreen"), "IsActive");
                bool second = Game.Get<bool>(Game.Get(self, "secondPlayerDeathScreen"), "IsActive");
                bool[] down = { first, second };
                for (int i = 0; i < 2; i++)
                {
                    if (down[i] && !(first && second))
                    {
                        Arcade.Players[i].StopCountdown();
                        Arcade.Players[i].StartCountdown();
                    }
                    else
                    {
                        Arcade.Players[i].StopCountdown();
                    }
                }
                object timer = Game.Get(self, "timerMainGO");
                object timerText = Game.Get(self, "timerText");
                if (first && second)
                {
                    Game.Call(self, "setBackgroundActive", true);
                    Arcade.GameCounting = true;
                    Arcade.GameCountdown = Config.ContinueSeconds;
                    object rect = U.Get(timer, "UnityEngine.RectTransform, UnityEngine.CoreModule");
                    U.Place(rect, 0, 0, 1, 1, 0.5f, 0.5f, 0, 0);
                    Game.Set(rect, "sizeDelta", U.V2(800, 800));
                    U.SetActive(timer, true);
                    Game.Set(timerText, "color", U.Color(1, 1, 1, 1));
                    Game.Set(timerText, "alignment", Enum.ToObject(Game.T("TMPro.TextAlignmentOptions, Unity.TextMeshPro"), 514));
                    object textRect = U.Get(timerText, "UnityEngine.RectTransform, UnityEngine.CoreModule");
                    Game.Set(textRect, "anchorMin", U.V2(0.5f, 0.5f));
                    Game.Set(textRect, "anchorMax", U.V2(0.5f, 0.5f));
                    Game.Set(textRect, "anchoredPosition", U.V2(0, 0));
                    Game.Set(timerText, "autoSizeTextContainer", false);
                    Game.Set(timerText, "enableAutoSizing", false);
                    Game.Set(textRect, "sizeDelta", U.V2(Game.Get<int>(null, "width", U.Screen), Game.Get<int>(null, "height", U.Screen)));
                    Coroutines.Stop("game countdown");
                    Coroutines.Start("game countdown", GameCountdown(timerText));
                }
                else
                {
                    Game.Call(self, "setBackgroundActive", false);
                    Arcade.GameCounting = false;
                    U.SetActive(timer, false);
                }
            }
            catch (Exception e)
            {
                Fail("death screens states", e);
            }
            return 0;
        }

        private static System.Collections.IEnumerator GameCountdown(object text)
        {
            string s = Arcade.GameContinueText();
            while (s != "" && Game.Alive(text))
            {
                U.SetText(text, s);
                yield return null;
                s = Arcade.GameContinueText();
            }
            U.SetText(text, "");
        }

        private static long DeathScreenRedrawPostfix(object self, long result)
        {
            try
            {
                U.SetActive(U.Find("group_ScaledBottom"), false);
                U.SetActive(U.Find("group_ScaledTop"), false);
            }
            catch (Exception e)
            {
                Fail("death screen", e);
            }
            return result;
        }

        // a player's death screen shown: its countdown text updated while it is
        private static long DeathScreenActivePrefix(object self, bool active, IntPtr frame)
        {
            try
            {
                if (active && !Game.Get<bool>(self, "IsActive"))
                {
                    int i = Convert.ToInt32(Game.Get(self, "owner"));
                    object t = U.Child(self, "txt_Continue");
                    if (t != null)
                        Coroutines.Start("death screen " + i, PlayerCountdown(self, U.Get(t, "TMPro.TextMeshProUGUI, Unity.TextMeshPro"), i));
                }
            }
            catch (Exception e)
            {
                Fail("death screen active", e);
            }
            return Run;
        }

        private static System.Collections.IEnumerator PlayerCountdown(object screen, object text, int i)
        {
            if (!Game.Alive(text))
                yield break;
            object rect = U.Get(text, "UnityEngine.RectTransform, UnityEngine.CoreModule");
            Game.Set(rect, "sizeDelta", U.V2(Game.Get<int>(null, "width", U.Screen), Game.Get<int>(null, "height", U.Screen)));
            // SetActive runs after this frame's prefix
            yield return null;
            while (Game.Alive(screen) && Game.Get<bool>(screen, "IsActive"))
            {
                U.SetText(text, Arcade.ContinueText(i));
                yield return null;
            }
        }

        private static long GameOverUpdatePrefix(object self, IntPtr frame)
        {
            try
            {
                U.SetText(Game.Get(self, "textField"), Texts.Get(Texts.Id.PressStartToSkip));
            }
            catch (Exception e)
            {
                Fail("game over", e);
            }
            return Run;
        }

        // the game over screen: start, or 3 s after the map's animation, closes it
        private static long GameOverInputsPrefix(object self, object input, IntPtr frame)
        {
            try
            {
                int i = input != null && input.Equals(Game.Get(self, "player2")) ? 1 : 0;
                if (Arcade.Pressed(i, Button.Start) || gameOverShown)
                {
                    gameOverShown = false;
                    Game.Set(self, "anyButtonPressed", true);
                    Game.Call(self, "handleGameOver");
                }
            }
            catch (Exception e)
            {
                Fail("game over inputs", e);
            }
            return 0;
        }

        private static long GameOverMapPostfix(object self, long result)
        {
            Coroutines.Start("game over map", GameOverShown());
            return result;
        }

        private static System.Collections.IEnumerator GameOverShown()
        {
            System.Collections.IEnumerator wait = Coroutines.Wait(3f);
            while (wait.MoveNext())
                yield return null;
            gameOverShown = true;
        }

        // ---- cutscenes

        // start: a player in the game skips, a down one joins (paid)
        private static long CutsceneInputsPrefix(object self, int type, object input, IntPtr frame)
        {
            try
            {
                Type cutscene = Type("HD_Cutscene");
                if ((bool)Game.CallStatic(cutscene, "IsSkippingDelayed") && !(bool)Game.CallStatic(cutscene, "IsReadyToSkipAfterDelay"))
                    return 0;
                if (!(bool)Game.CallStatic(cutscene, "CanSkip"))
                    return 0;
                if (Game.Get<bool>(self, "playerIsSkippingCutscene") || !Arcade.Pressed(type, Button.Start))
                    return 0;
                if (Up(type))
                {
                    Game.Set(self, "playerIsSkippingCutscene", true);
                    Game.Set(self, "playerCurrentlySkippingCutscene", Enum.ToObject(Type("PlayerType"), type));
                    Game.CallStatic(cutscene, "Skip");
                }
                else
                {
                    object hp = GamePlayer(type);
                    if (hp != null)
                        Join(hp, type);
                }
            }
            catch (Exception e)
            {
                Fail("cutscene inputs", e);
            }
            return 0;
        }

        // the timeline cutscenes (level ends, boss intros): start skips
        private static long SkipControllerPrefix(object self, IntPtr frame)
        {
            try
            {
                bool combat = Game.Alive(Game.Get(null, "Instance", Type("HD_PlayerCombatManager")));
                for (int i = 0; i < 2; i++)
                {
                    if (!Arcade.Pressed(i, Button.Start) || (combat && !Up(i)))
                        continue;
                    float duration = Game.Get<float>(self, "skipDuration");
                    Game.Set(self, "skipTimer", duration);
                    Game.Call(self, "changeSkipTimer", 0f);
                    Game.Call(Game.Get(self, "view"), "HideHint", duration);
                }
            }
            catch (Exception e)
            {
                Fail("skip", e);
            }
            return 0;
        }

        private static long SkipViewAwakePostfix(object self, long result)
        {
            try
            {
                object hint = Game.Get(self, "skipHint");
                U.SetText(hint, Texts.Get(Texts.Id.PressStartToSkip));
                Game.Set(hint, "color", U.Color(1, 1, 1, 1));
                object blinking = Game.Get(self, "skipBlinkingText");
                U.SetAlpha(Game.Get(blinking, "Graphic"), 1f);
                Game.Set(blinking, "enabled", true);
                U.SetAlpha(Game.Get(self, "skipIndicatorImage"), 0f);
            }
            catch (Exception e)
            {
                Fail("skip view", e);
            }
            return result;
        }

        private static long SkipHintPrefix(object self, IntPtr frame)
        {
            try
            {
                U.SetText(Game.Get(self, "skipHint"), Texts.Get(Texts.Id.PressStartToSkip));
            }
            catch (Exception e)
            {
                Fail("skip hint", e);
            }
            return 0;
        }

        // a PRESS START TO SKIP per player, in the top corners
        private static long CutsceneUIAwakePostfix(object self, long result)
        {
            try
            {
                object hint = Game.Get(self, "skipHint");
                U.SetText(hint, "<size=30>" + Texts.Get(Texts.Id.PressStartToSkip) + "</size>");
                Game.Set(hint, "color", U.Color(1, 1, 1, 1));
                Game.Set(hint, "verticalAlignment", Enum.ToObject(Game.T("TMPro.VerticalAlignmentOptions, Unity.TextMeshPro"), 256));
                object blinking = Game.Get(self, "skipBlinkingText");
                object top = Game.Call(Game.Get(self, "transform"), "Find", "panel_Top");
                if (!Game.Alive(blinking) || !Game.Alive(top))
                    return result;
                object topRect = U.Get(top, "UnityEngine.RectTransform, UnityEngine.CoreModule");
                float topHeight = FieldOf(Game.Get(topRect, "sizeDelta"), "y");
                object preferred = Game.Call(hint, "GetPreferredValues");
                float w = FieldOf(preferred, "x"), hgt = FieldOf(preferred, "y");
                int sw = Game.Get<int>(null, "width", U.Screen), sh = Game.Get<int>(null, "height", U.Screen);
                for (int i = 0; i < 2; i++)
                {
                    object copy = U.Instantiate(blinking, Game.Get(Game.Get(blinking, "transform"), "parent"));
                    Game.Set(copy, "name", i == 0 ? "P1_PressStart" : "P2_PressStart");
                    object text = U.Get(copy, "TMPro.TMP_Text, Unity.TextMeshPro");
                    // left / right
                    Game.Set(text, "alignment", Enum.ToObject(Game.T("TMPro.TextAlignmentOptions, Unity.TextMeshPro"), i == 0 ? 513 : 516));
                    object rect = U.Get(copy, "UnityEngine.RectTransform, UnityEngine.CoreModule");
                    Game.Set(rect, "anchorMin", U.V2(i, 1));
                    Game.Set(rect, "anchorMax", U.V2(i, 1));
                    object pos = Game.Get(rect, "position");
                    float x = i == 0 ? 30f : sw - Game.Get<float>(hint, "preferredWidth") - 30f;
                    Game.Set(rect, "position", U.V3(x, sh + topHeight - 30f, FieldOf(pos, "z")));
                    Game.Set(rect, "pivot", U.V2(0, 1));
                    Type axis = Game.T("UnityEngine.RectTransform+Axis, UnityEngine.CoreModule");
                    Game.Call(rect, "SetSizeWithCurrentAnchors", Enum.ToObject(axis, 0), w);
                    Game.Call(rect, "SetSizeWithCurrentAnchors", Enum.ToObject(axis, 1), hgt);
                    Game.Call(Game.Get(copy, "transform"), "SetParent", top);
                }
            }
            catch (Exception e)
            {
                Fail("cutscene UI", e);
            }
            return result;
        }

        private static float FieldOf(object value, string name)
        {
            return (float)value.GetType().GetField(name).GetValue(value);
        }

        private static long CutsceneHintPrefix(object self, IntPtr frame)
        {
            try
            {
                U.SetText(Game.Get(self, "skipHint"), "");
            }
            catch (Exception e)
            {
                Fail("cutscene hint", e);
            }
            return 0;
        }

        private static long CutsceneUIDisablePrefix(object self, IntPtr frame)
        {
            try
            {
                foreach (object t in U.Children(self, true))
                {
                    string n = U.Name(t);
                    if (n == "P1_PressStart" || n == "P2_PressStart")
                        U.SetActive(t, false);
                }
            }
            catch (Exception e)
            {
                Fail("cutscene UI disable", e);
            }
            return Run;
        }

        private static long CutsceneHoldTextsPrefix(object self, IntPtr frame)
        {
            try
            {
                foreach (string f in new[] { "holdTextP1", "holdTextP2" })
                {
                    object t = Game.Get(self, f);
                    U.SetAlpha(t, 0f);
                    U.SetActive(t, true);
                }
                foreach (object t in U.Children(self, true))
                {
                    string n = U.Name(t);
                    if (n != "P1_PressStart" && n != "P2_PressStart")
                        continue;
                    U.SetActive(t, true);
                    object text = U.Get(t, "TMPro.TMP_Text, Unity.TextMeshPro", true);
                    if (text != null)
                        Game.Call(Game.Get(text, "canvasRenderer"), "SetAlpha", 0f);
                }
            }
            catch (Exception e)
            {
                Fail("cutscene hold texts", e);
            }
            return 0;
        }

        // the skip texts of the players in the game
        private static long CutsceneUIUpdatePrefix(object self, IntPtr frame)
        {
            try
            {
                bool canSkip = (bool)Game.CallStatic(Type("HD_Cutscene"), "CanSkip");
                for (int i = 0; i < 2; i++)
                {
                    object o = U.Find(i == 0 ? "P1_PressStart" : "P2_PressStart");
                    if (o == null)
                        continue;
                    object text = U.Get(o, "TMPro.TMP_Text, Unity.TextMeshPro", true);
                    object hold = Game.Get(self, i == 0 ? "holdTextP1" : "holdTextP2");
                    bool up = Up(i);
                    if (text != null)
                        Game.Call(Game.Get(text, "canvasRenderer"), "SetAlpha", up && canSkip ? 1f : 0f);
                    if (Game.Alive(hold))
                        Game.Call(Game.Get(hold, "canvasRenderer"), "SetAlpha", up ? 1f : 0f);
                }
            }
            catch (Exception e)
            {
                Fail("cutscene UI update", e);
            }
            return Run;
        }

        // ---- the players' texts

        // PRESS START / INSERT COIN in the player's corner (a copy of its NO AMMO text)
        private static long PlayerUIAwakePrefix(object self, IntPtr frame)
        {
            try
            {
                object noAmmo = Game.Get(self, "noAmmoText");
                int player = -1;
                foreach (object t in U.Children(self, true))
                {
                    string n = U.Name(t);
                    if (n == "PlayerUI_Player1")
                        player = 0;
                    else if (n == "PlayerUI_Player2")
                        player = 1;
                    if (player >= 0)
                        break;
                }
                if (player < 0 || !Game.Alive(noAmmo))
                    return Run;
                object text = U.Instantiate(noAmmo, Game.Get(self, "transform"));
                Game.Set(text, "name", player == 0 ? "P1_InGameInfoText" : "P2_InGameInfoText");
                object rect = U.Get(text, "UnityEngine.RectTransform, UnityEngine.CoreModule");
                U.Place(rect, player, 0, player, 0, player, 0, 0, 0);
                Game.Set(text, "color", U.Color(1, 1, 1, 1));
                Game.Set(text, "fontSize", 45f);
                Game.Set(text, "fontSizeMin", 20f);
                Game.Set(text, "fontSizeMax", 60f);
                Game.Set(text, "enableAutoSizing", false);
                Game.Set(text, "autoSizeTextContainer", false);
                if (Screens.Font != null)
                {
                    Game.Set(text, "font", Screens.Font);
                    Game.Set(text, "fontMaterial", Screens.FontMaterial);
                }
                Game.Set(text, "horizontalAlignment", Enum.ToObject(Game.T("TMPro.HorizontalAlignmentOptions, Unity.TextMeshPro"), 2));
                playerTexts[player] = text;
            }
            catch (Exception e)
            {
                Fail("player UI", e);
            }
            return Run;
        }

        private static long ScoreDisplayPrefix(object self, bool active, IntPtr frame)
        {
            Marshal.WriteInt64(Arg(frame, 1), 0);
            return Run;
        }

        // no weapon names
        private static long WeaponTextPrefix(object self, object name, IntPtr frame)
        {
            try
            {
                U.SetText(Game.Get(self, "weaponText"), "");
            }
            catch (Exception e)
            {
                Fail("weapon text", e);
            }
            return 0;
        }

        // a down player's text shown, an alive one's hidden
        private static long PlayerUIHealthPrefix(object self, object health, int diff, IntPtr frame)
        {
            try
            {
                object owner = Game.Get(self, "owner");
                if (!Game.Alive(owner) || !Game.Alive(health))
                    return Run;
                int i = PlayerIndex(owner);
                if (Game.Alive(playerTexts[i]))
                    U.SetActive(playerTexts[i], Game.Get<int>(health, "HealthCurrent") <= 0);
            }
            catch (Exception e)
            {
                Fail("player UI health", e);
            }
            return Run;
        }
    }
}
