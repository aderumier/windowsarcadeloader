// The arcade screens: the attract mode (the title's videos, then the leaderboard; start begins
// a game, paid), the level's end and rank (closed by start or by themselves), the agent name
// (start confirms), the game's end leaderboard.
using System;
using System.Collections;

namespace WAL.HotdArcade
{
    public static class Screens
    {
        private const long Run = Detour.Run;
        // the title's font, for our texts
        public static object Font, FontMaterial;
        // the leaderboard shown by the attract mode (not after a game)
        private static bool attractLeaderboard;
        // the music and the video faded out before the clip's end (once a clip)
        private static bool canFadeOut = true;
        private static object rankingBackground;

        private static Type T(string name)
        {
            return Game.T(name);
        }

        private static void Fail(string hook, Exception e)
        {
            Detour.Log(hook + ": " + e);
        }

        internal static void Install()
        {
            Type h = typeof(Screens);
            Detour.Hook("HD_MainMenuMovieController", "Awake", 0, h, "TitleAwakePrefix");
            Detour.Hook("HD_MainMenuMovieController", "Start", 0, h, "TitleStartPrefix");
            Detour.Hook("HD_MainMenuMovieController", "Update", 0, h, "TitleUpdatePrefix");
            Detour.Hook("HD_MainMenuMovieController", "OnVideoPlayerLoopPointReached", 0, h, "TitleVideoEndPrefix");
            Detour.Hook("HD_MainMenuMovieController", "OnVideoPlayerRestart", 0, h, "TitleVideoRestartPrefix");
            Detour.Hook("HD_PressAnyKeyDisplay", "OnEnable", 0, h, "Skip0");
            Detour.Hook("HD_PressAnyKeyDisplay", "OnDisable", 0, h, "Skip0");
            Detour.Hook("HD_LeaderboardMenu", "displayLeaderboard", 2, h, "LeaderboardPrefix");
            Detour.Hook("HD_LeaderboardMenu", "displayLocalLeaderboard", 1, h, "LocalLeaderboardPrefix");
            Detour.Hook("HD_LeaderboardMenu", "displayLeaderboardData", 2, h, "LeaderboardDataPrefix");
            Detour.Hook("HD_LeaderboardItem", "setPartsActive", 1, h, "LeaderboardItemPrefix");
            Detour.Hook("HD_LevelCompleteMenu", "Open", 0, h, null, "LevelCompleteOpenPostfix");
            Detour.Hook("HD_LevelCompleteMenu", "setPlayerValues", 1, h, "LevelCompleteValuesPrefix");
            Detour.Hook("HD_LevelCompleteTrigger", "Show", 0, h, "LevelCompleteShowPrefix");
            Detour.Hook("HD_RankMenu", "Awake", 0, h, null, "RankAwakePostfix");
            Detour.Hook("HD_AgentNameMenu", "addActionsToPlayers", 0, h, "Skip0");
            Detour.Hook("HD_AgentNameMenu", "OnEnable", 0, h, "AgentNameEnablePrefix");
            Detour.Hook("HD_AgentNameMenu", "OnContinue", 0, h, "AgentNameContinuePrefix");
            Detour.Hook("HD_AgentNameMenu", "savePlayerName", 1, h, "AgentNameSavePrefix");
        }

        private static long Skip0(object self, IntPtr frame)
        {
            return 0;
        }

        // ---- the title: its videos, our texts

        private static object PressText(object title)
        {
            object display = Game.Get(title, "pressAnyKeyDisplay");
            return Game.Alive(display) ? Game.Get(display, "textField") : null;
        }

        private static object RootSize(object rect)
        {
            object root = Game.Get(rect, "root");
            object rootRect = Game.Alive(root) ? U.Get(root, "UnityEngine.RectTransform, UnityEngine.CoreModule") : null;
            return rootRect == null ? null : Game.Get(rootRect, "sizeDelta");
        }

        // A full screen black image under `parent` (the leaderboard's background), hidden.
        private static object Backdrop(object parent, string name)
        {
            object go = Activator.CreateInstance(U.GameObject, name);
            object rect = Game.Call(go, "AddComponent", U.RectTransform);
            Game.Call(rect, "SetParent", Game.Get(parent, "transform"), false);
            Game.Set(rect, "localScale", U.V3(1, 1, 1));
            U.Place(rect, 0, 0, 1, 1, 0.5f, 0.5f, 0, 0);
            Game.Set(rect, "sizeDelta", U.V2(0, 0));
            object image = Game.Call(go, "AddComponent", T("UnityEngine.UI.Image, UnityEngine.UI"));
            Game.Set(image, "color", U.Color(0, 0, 0, 0));
            Game.Set(image, "raycastTarget", false);
            return image;
        }

        private static long TitleAwakePrefix(object self, IntPtr frame)
        {
            try
            {
                object text = PressText(self);
                if (text == null)
                    return Run;
                rankingBackground = Backdrop(self, "WAL_RankingBackground");
                U.SetText(text, Arcade.StartText(Config.CreditsToStart));
                Game.Set(text, "alignment", Enum.ToObject(T("TMPro.TextAlignmentOptions, Unity.TextMeshPro"), 514));
                Game.Set(text, "verticalAlignment", Enum.ToObject(T("TMPro.VerticalAlignmentOptions, Unity.TextMeshPro"), 1024));
                Game.Set(text, "autoSizeTextContainer", false);
                Game.Set(text, "enableAutoSizing", false);
                Font = Game.Get(text, "font");
                FontMaterial = Game.Get(text, "fontMaterial");
                // the text at the bottom of the screen
                object display = Game.Get(self, "pressAnyKeyDisplay");
                object rect = U.Get(display, "UnityEngine.RectTransform, UnityEngine.CoreModule");
                object size = RootSize(rect);
                if (size != null)
                {
                    U.Place(rect, 0.5f, 0, 0.5f, 0, 0.5f, 0, 0, 100);
                    Game.Set(rect, "sizeDelta", size);
                    object textRect = U.Get(text, "UnityEngine.RectTransform, UnityEngine.CoreModule");
                    Game.Set(textRect, "anchorMin", U.V2(0.5f, 0.5f));
                    Game.Set(textRect, "anchorMax", U.V2(0.5f, 0.5f));
                    Game.Set(textRect, "anchoredPosition", U.V2(0, 0));
                    Game.Set(textRect, "sizeDelta", size);
                }
            }
            catch (Exception e)
            {
                Fail("title awake", e);
            }
            return Run;
        }

        // the title video from the start, no menu
        private static long TitleStartPrefix(object self, IntPtr frame)
        {
            try
            {
                U.SetAlpha(Game.Get(self, "blackScreenImage"), 1f);
                Game.Set(self, "unfadedOnStart", false);
                object controller = Game.Get(self, "mainMenuVideoController");
                Game.Call(controller, "PlayClip", Game.Get(self, "mainVideoClip"), true, 0.5f);
                Game.Call(self, "setVideo", true);
            }
            catch (Exception e)
            {
                Fail("title start", e);
                return Run;
            }
            return 0;
        }

        private static long TitleUpdatePrefix(object self, IntPtr frame)
        {
            try
            {
                U.SetActive(U.Find("canvas_MainMenu"), false);
                object controller = Game.Get(self, "mainMenuVideoController");
                object clip = Game.Get(controller, "CurrentVideoClip");
                if (Game.Alive(clip) && canFadeOut)
                {
                    bool main = U.Name(clip) == U.Name(Game.Get(self, "mainVideoClip"));
                    double time = Convert.ToDouble(Game.Get(controller, "CurrentVideoTime"));
                    double length = Convert.ToDouble(Game.Get(clip, "length"));
                    // the music and the picture faded out before the clip's end
                    if (time > 5.0 || !main)
                    {
                        float fade = main ? 4f : 3f;
                        if (time > length - fade)
                        {
                            object movie = U.Child(self, "img_Movie");
                            object image = movie == null ? null : U.Get(movie, "UnityEngine.UI.RawImage, UnityEngine.UI");
                            if (image != null)
                            {
                                canFadeOut = false;
                                Coroutines.Start("title fade", FadeOut(main ? 3f : 2f, image));
                            }
                        }
                    }
                }
                U.SetText(PressText(self), Arcade.StartText(Config.CreditsToStart));
                // a start once the title is loaded (the level loader ignores one before)
                object loader = Game.Get(null, "Instance", T("MP_LevelLoader"));
                if (!Game.Alive(loader) || !Game.Get<bool>(loader, "LevelIsFullyLoaded") || Game.Get<bool>(loader, "IsLoadingScreenVisible"))
                    return 0;
                for (int i = 0; i < 2; i++)
                {
                    if (Arcade.Players[i].Waiting && Arcade.Pressed(i, Button.Start))
                    {
                        StartGame(i);
                        break;
                    }
                }
            }
            catch (Exception e)
            {
                Fail("title update", e);
            }
            return 0;
        }

        // A game from the title: the first player's start loads the first level, the other's
        // joins (paid).
        private static void StartGame(int player)
        {
            if (!Arcade.Pay(player))
                return;
            bool first = Arcade.Players[0].Waiting && Arcade.Players[1].Waiting;
            Arcade.Players[player].Waiting = false;
            U.Sound("event:/UI/UI_pistolShot");
            if (!first)
                return;
            Detour.Log("player " + (player + 1) + " starts a game");
            object difficulty = Enum.ToObject(T("Difficulty"), Config.Difficulty);
            object state = Game.Get(null, "PlaythroughState", T("HD_SaveDataHandler"));
            Game.Call(state, "ResetDataWhenStartingNewGame", Enum.ToObject(T("GameMode"), 0), Enum.ToObject(T("ScoreMode"), 0), Enum.ToObject(T("MultiplayerMode"), 2), difficulty);
            Game.CallStatic(T("HD_GameManager"), "ChangeDifficulty", difficulty);
            object score = Game.Get(null, "Instance", T("HD_ScoreManager"));
            Game.Call(score, "SetScoreMode", Enum.ToObject(T("ScoreMode"), 0));
            Game.Call(score, "SetMultiplayerScoreMode", Enum.ToObject(T("MultiplayerMode"), 2));
            Game.CallStatic(T("MP_HintsManager"), "ForceCleanState");
            Game.Call(Game.Get(null, "Instance", T("MP_LevelLoader")), "LoadGameplayLevel", 0);
        }

        private static IEnumerator FadeOut(float duration, object image)
        {
            object emitter = null, instance = null;
            float volume = 1f;
            try
            {
                object manager = Game.Get(null, "instance", T("MP_MusicManager"));
                emitter = Game.Alive(manager) ? Game.Get(manager, "eventEmitter") : null;
                instance = Game.Alive(emitter) ? Game.Get(emitter, "instance") : null;
                if (instance != null)
                {
                    object[] args = { 0f };
                    instance.GetType().GetMethod("getVolume", new[] { typeof(float).MakeByRefType() }).Invoke(instance, args);
                    volume = (float)args[0];
                }
            }
            catch (Exception e)
            {
                Fail("music volume", e);
                instance = null;
            }
            float alpha = U.Alpha(image);
            float elapsed = 0f;
            while (elapsed < duration)
            {
                elapsed += U.DeltaTime;
                float k = Math.Min(1f, elapsed / duration);
                if (instance != null)
                    instance.GetType().GetMethod("setVolume").Invoke(instance, new object[] { volume * (1f - k) });
                U.SetAlpha(image, alpha * (1f - k));
                yield return null;
            }
        }

        private static IEnumerator Fade(object graphic, float to, float duration)
        {
            float from = U.Alpha(graphic);
            float elapsed = 0f;
            while (elapsed < duration && Game.Alive(graphic))
            {
                elapsed += U.DeltaTime;
                U.SetAlpha(graphic, from + (to - from) * Math.Min(1f, elapsed / duration));
                yield return null;
            }
        }

        // a clip's end: the leaderboard 11 s, then the other clip
        private static long TitleVideoEndPrefix(object self, IntPtr frame)
        {
            try
            {
                Type music = T("MP_MusicManager");
                Game.CallStatic(music, "StopAdditionalMusic");
                Game.CallStatic(music, "StopMusic");
                Game.Call(Game.Get(self, "videoPlayer"), "Pause");
                attractLeaderboard = true;
                Coroutines.Start("attract leaderboard", AttractLeaderboard(self));
                object display = Game.Get(self, "pressAnyKeyDisplay");
                object menu = Game.Get(display, "menuToOpen");
                object button = U.Child(menu, "btn_Leaderboard");
                if (button != null)
                {
                    Coroutines.Start("ranking background", Fade(rankingBackground, 0.85f, 2f));
                    object b = U.Get(button, "MP_Button");
                    Game.Call(Game.Get(b, "onClick"), "Invoke");
                }
            }
            catch (Exception e)
            {
                Fail("title video end", e);
            }
            return 0;
        }

        private static IEnumerator AttractLeaderboard(object title)
        {
            IEnumerator wait = Coroutines.Wait(9f);
            while (wait.MoveNext())
                yield return null;
            Coroutines.Start("ranking background", Fade(rankingBackground, 0f, 2f));
            wait = Coroutines.Wait(2f);
            while (wait.MoveNext())
                yield return null;
            if (!Game.Alive(title))
                yield break;
            Game.Call(title, "swapVideo");
            object controller = Game.Get(title, "mainMenuVideoController");
            object clip = Game.Get(controller, "CurrentVideoClip");
            bool main = Game.Alive(clip) && U.Name(clip) == U.Name(Game.Get(title, "mainVideoClip"));
            // level 2's music under the main clip, the title's under the other
            Game.CallStatic(T("MP_MusicManager"), "PlayMusic", Enum.ToObject(T("MusicType"), !Config.AttractSound ? -1 : main ? 2 : 8), false);
        }

        private static long TitleVideoRestartPrefix(object self, IntPtr frame)
        {
            canFadeOut = true;
            Arcade.LampsOff = false;
            return Run;
        }

        // ---- the leaderboards: the arcade one, local

        private static long LeaderboardPrefix(object self, int dataType, IntPtr type, IntPtr frame)
        {
            // LeaderboardDataType.Local (0)
            System.Runtime.InteropServices.Marshal.WriteInt64(new IntPtr(frame.ToInt64() - 16), 0);
            return Run;
        }

        // The arcade leaderboard's type (arcade difficulty, original, competitive, classic):
        // four ints, in a struct passed by address.
        private static void ArcadeType(IntPtr type)
        {
            int[] values = { 3, 2, 0, 0 };
            System.Runtime.InteropServices.Marshal.Copy(values, 0, type, 4);
        }

        private static long LocalLeaderboardPrefix(object self, IntPtr type, IntPtr frame)
        {
            ArcadeType(type);
            return Run;
        }

        private static long LeaderboardDataPrefix(object self, int scoreMode, object datas, IntPtr frame)
        {
            try
            {
                foreach (object t in U.Children(self, false))
                {
                    string n = U.Name(t);
                    if (n == "canvas_LeaderboardMenu")
                        U.SetActive(t, true);
                    if (n == "img_MenuBackground" || n == "canvas_LeaderboardTop")
                        U.SetActive(t, false);
                    else if (n == "btn_Continue" && !attractLeaderboard)
                    {
                        object b = U.Get(t, "MP_Button");
                        object text = U.Get(b, "TMPro.TMP_Text, Unity.TextMeshPro", true);
                        U.SetText(text, Texts.Get(Texts.Id.PressStartToSkip));
                        U.SetAlpha(text, 0f);
                        Coroutines.Start("leaderboard", Leaderboard(self, b, 6f, false));
                    }
                }
                if (attractLeaderboard)
                    Coroutines.Start("leaderboard", Leaderboard(self, null, 10f, true));
            }
            catch (Exception e)
            {
                Fail("leaderboard", e);
            }
            return Run;
        }

        // Closed after `seconds` or by start (after a game: a player in the game's).
        private static IEnumerator Leaderboard(object menu, object button, float seconds, bool attract)
        {
            while (seconds > 0f)
            {
                bool start = false;
                for (int i = 0; i < 2; i++)
                    start |= Arcade.Pressed(i, Button.Start) && (attract || Up(i));
                if (start)
                    break;
                seconds -= U.DeltaTime;
                yield return null;
            }
            if (Game.Alive(menu))
                Game.Call(menu, "Close");
            if (button != null && Game.Alive(button))
                Game.Call(Game.Get(button, "onClick"), "Invoke");
            attractLeaderboard = false;
        }

        private static bool Up(int player)
        {
            object m = Game.Get(null, "Instance", T("HD_PlayerCombatManager"));
            return Game.Alive(m) && Convert.ToInt32(Game.Call(m, "GetPlayerState", Enum.ToObject(T("PlayerType"), player))) == 1;
        }

        // the leaderboard's rows not selectable (white, no highlight)
        private static long LeaderboardItemPrefix(object self, bool active, IntPtr frame)
        {
            try
            {
                U.SetActive(Game.Get(self, "rankFieldMainGO"), active);
                object button = Game.Get(self, "button");
                if (Game.Get<bool>(button, "interactable") != active)
                    Game.Set(button, "interactable", active);
                White(button);
            }
            catch (Exception e)
            {
                Fail("leaderboard item", e);
                return Run;
            }
            return 0;
        }

        private static void White(object button)
        {
            object colors = Game.Get(button, "colors");
            object white = U.Color(1, 1, 1, 1);
            foreach (string c in new[] { "highlightedColor", "normalColor", "pressedColor", "selectedColor" })
                Game.Set(colors, c, white);
            Game.Set(button, "colors", colors);
        }

        // ---- a level's end

        private static void LevelButtons(object menu, bool white, Action<object> each)
        {
            foreach (object t in U.Children(menu, false))
            {
                string n = U.Name(t);
                if (n == "btn_MainMenu")
                    U.SetActive(t, false);
                else if (n == "btn_NextLevel" || n == "btn_Continue")
                {
                    object b = U.Get(t, "MP_Button");
                    if (white)
                        White(b);
                    each(b);
                }
            }
        }

        private static long LevelCompleteOpenPostfix(object self, long result)
        {
            try
            {
                LevelButtons(self, false, b => U.SetText(U.Get(b, "TMPro.TMP_Text, Unity.TextMeshPro", true), Texts.Get(Texts.Id.PressStartToSkip)));
            }
            catch (Exception e)
            {
                Fail("level complete", e);
            }
            return result;
        }

        // no continue counted (the arcade's are free of the game's tokens)
        private static long LevelCompleteValuesPrefix(object self, bool multiplayer, IntPtr frame)
        {
            try
            {
                object state = Game.Get(null, "PlaythroughState", T("HD_SaveDataHandler"));
                foreach (string p in new[] { "PlayerOne", "PlayerTwo" })
                {
                    object data = Game.Get(state, p);
                    Game.Set(data, "Continues", Game.Get(data, "ContinuesSpent"));
                }
            }
            catch (Exception e)
            {
                Fail("level values", e);
            }
            return Run;
        }

        // the next level after 10 s, or a player's start
        private static long LevelCompleteShowPrefix(object self, IntPtr frame)
        {
            try
            {
                if (Game.Get<bool>(self, "triggered"))
                    return Run;
                Arcade.LampsOff = true;
                LevelButtons(Game.Get(self, "menu"), true, b => Coroutines.Start("next level", NextLevel(b)));
            }
            catch (Exception e)
            {
                Fail("level show", e);
            }
            return Run;
        }

        private static IEnumerator NextLevel(object button)
        {
            float seconds = 10f;
            while (seconds > 0f)
            {
                if ((Arcade.Pressed(0, Button.Start) && Up(0)) || (Arcade.Pressed(1, Button.Start) && Up(1)))
                    break;
                seconds -= U.DeltaTime;
                yield return null;
            }
            Arcade.LampsOff = false;
            if (Game.Alive(button))
                Game.Call(Game.Get(button, "onClick"), "Invoke");
        }

        // the rank screen continues by itself after 6 s
        private static long RankAwakePostfix(object self, long result)
        {
            try
            {
                Arcade.LampsOff = true;
                foreach (object t in U.Children(self, false))
                {
                    string n = U.Name(t);
                    if (n == "img_MenuBackground")
                        U.SetActive(t, false);
                    else if (n == "btn_Continue")
                    {
                        object b = U.Get(t, "MP_Button");
                        object text = U.Get(b, "TMPro.TMP_Text, Unity.TextMeshPro", true);
                        U.SetText(text, Texts.Get(Texts.Id.PressStartToSkip));
                        U.SetAlpha(text, 0f);
                        Coroutines.Start("rank", Rank(b));
                    }
                }
            }
            catch (Exception e)
            {
                Fail("rank", e);
            }
            return result;
        }

        private static IEnumerator Rank(object button)
        {
            IEnumerator wait = Coroutines.Wait(6f);
            while (wait.MoveNext())
                yield return null;
            if (Game.Alive(button))
                Game.Call(Game.Get(button, "onClick"), "Invoke");
        }

        // ---- the agent name: shot letters, start confirms

        private static long AgentNameEnablePrefix(object self, IntPtr frame)
        {
            try
            {
                object prompt = PromptText(self);
                Coroutines.Start("agent name", AgentName(self, prompt));
            }
            catch (Exception e)
            {
                Fail("agent name", e);
            }
            return Run;
        }

        // "PRESS START" under the name, the title's font, faded in.
        private static object PromptText(object menu)
        {
            if (Font == null)
                return null;
            object go = Activator.CreateInstance(U.GameObject, "WAL_AgentNamePrompt");
            object rect = Game.Call(go, "AddComponent", U.RectTransform);
            Game.Call(rect, "SetParent", Game.Get(menu, "transform"), false);
            Game.Set(rect, "localScale", U.V3(1, 1, 1));
            U.Place(rect, 0.5f, 0, 0.5f, 0, 0.5f, 0, 0, 40);
            Game.Set(rect, "sizeDelta", U.V2(1600, 120));
            object text = Game.Call(go, "AddComponent", T("TMPro.TextMeshProUGUI, Unity.TextMeshPro"));
            Game.Set(text, "font", Font);
            Game.Set(text, "fontSize", 60f);
            Game.Set(text, "alignment", Enum.ToObject(T("TMPro.TextAlignmentOptions, Unity.TextMeshPro"), 514));
            Game.Set(text, "text", Texts.Get(Texts.Id.PressStart));
            Game.Set(text, "color", U.Color(1, 1, 1, 0));
            Game.Set(text, "raycastTarget", false);
            return text;
        }

        private static IEnumerator AgentName(object menu, object prompt)
        {
            float elapsed = 0f;
            while (Game.Alive(menu))
            {
                elapsed += U.DeltaTime;
                if (prompt != null)
                    U.SetAlpha(prompt, Math.Min(1f, elapsed / 2f) * (((int)(elapsed * 2f) & 1) == 0 ? 1f : 0.4f));
                if (elapsed > 2f && ((Arcade.Pressed(0, Button.Start) && Up(0)) || (Arcade.Pressed(1, Button.Start) && Up(1))))
                {
                    Game.Call(menu, "OnContinue");
                    break;
                }
                yield return null;
            }
            if (prompt != null && Game.Alive(prompt))
                Game.CallStatic(U.Object, "Destroy", Game.Get(prompt, "gameObject"));
        }

        // an empty name: AAA
        private static long AgentNameContinuePrefix(object self, IntPtr frame)
        {
            try
            {
                string text = (Game.Call(Game.Get(self, "typewriter"), "GetInputTextReceived") as string ?? "").Trim();
                Game.Call(self, "handleContinue", text.Length == 0 ? "AAA" : text);
            }
            catch (Exception e)
            {
                Fail("agent name continue", e);
                return Run;
            }
            return 0;
        }

        // the best of the players' scores in the arcade leaderboard
        private static long AgentNameSavePrefix(object self, object name, IntPtr frame)
        {
            try
            {
                object state = Game.Get(null, "PlaythroughState", T("HD_SaveDataHandler"));
                object type = Game.Call(state, "GetCurrentLeaderboardType");
                Type lt = type.GetType();
                lt.GetField("Difficulty").SetValue(type, Enum.ToObject(T("Difficulty"), 3));
                lt.GetField("GameMode").SetValue(type, Enum.ToObject(T("GameMode"), 0));
                lt.GetField("MultiplayerMode").SetValue(type, Enum.ToObject(T("MultiplayerMode"), 2));
                lt.GetField("ScoreMode").SetValue(type, Enum.ToObject(T("ScoreMode"), 0));
                object scores = Game.Get(null, "Instance", T("HD_ScoreManager"));
                int best = Convert.ToInt32(Game.Call(scores, "GetPlayerFinalScore", Enum.ToObject(T("PlayerType"), 0)));
                if (Game.Get<bool>(state, "IsMultiplayer"))
                    best = Math.Max(best, Convert.ToInt32(Game.Call(scores, "GetPlayerFinalScore", Enum.ToObject(T("PlayerType"), 1))));
                object board = Game.Get(null, "LocalLeaderboardData", T("HD_SaveDataHandler"));
                foreach (System.Reflection.MethodInfo m in board.GetType().GetMethods())
                {
                    if (m.Name == "TryToSavePlayerResults" && m.GetParameters().Length == 3)
                        m.Invoke(board, new object[] { type, best, name });
                }
                Game.CallStatic(T("MegaPixel.SaveLoadSystem.MP_SaveLoad"), "Save", self, null, true, 1f);
            }
            catch (Exception e)
            {
                Fail("agent name save", e);
                return Run;
            }
            return 0;
        }
    }
}
