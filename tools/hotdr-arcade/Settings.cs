// The game's settings for the arcade game, set on its save data once loaded (before they are
// applied): picture, sound, language, the players' gameplay settings, the playthrough's mode.
using System;

namespace WAL.HotdArcade
{
    public static class Settings
    {
        public static void Apply(object data)
        {
            object s = Game.Get(data, "GameSettings");
            if (s != null)
            {
                Set(s, "CurrentResolution", Activator.CreateInstance(Game.T("MP_ScreenResolution"), Config.Width, Config.Height));
                // a full screen window: the picture scaled to the desktop (no mode change)
                SetEnum(s, "FullScreenMode", 1);
                SetEnum(s, "ShadowQuality", 1);
                SetEnum(s, "AntiAliasing", 1);
                Set(s, "BloomEnabled", true);
                Set(s, "MotionBlurEnabled", false);
                Set(s, "AmbientOcclusionEnabled", true);
                Set(s, "HideHUD", false);
                Set(s, "HUDScale", 1f);
                Set(s, "VSyncEnabled", true);
                Set(s, "Brightness", 50f);
                SetEnum(s, "ScoreNotificationsMode", 0);
                foreach (string player in new[] { "PlayerOneGameplaySettings", "PlayerTwoGameplaySettings" })
                {
                    object g = Game.Get(s, player);
                    if (g == null)
                        continue;
                    SetEnum(g, "AimAssist", 0);
                    Set(g, "UseAutoReload", false);
                    Set(g, "DisplayAmmoOnCrosshair", false);
                    Set(g, "CrosshairDisabled", !Config.Crosshairs);
                }
                Set(s, "MasterVolume", 1f);
                Set(s, "MusicVolume", 0.9f);
                Set(s, "SFXVolume", 0.94f);
                Set(s, "UIVolume", 0.97f);
                Set(s, "DialogsVolume", 1f);
                Set(s, "ShotVolume", 0.95f);
                foreach (string mute in new[] { "MuteMasterSounds", "MuteMusic", "MuteSFX", "MuteUI", "MuteDialogs", "MuteShots", "MuteReload" })
                    Set(s, mute, false);
                SetEnum(s, "CurrentLanguage", Config.Language);
                Set(s, "WasLanguageSetFromDevice", true);
            }
            object p = Game.Get(data, "PlaythroughStateData");
            if (p != null)
            {
                SetEnum(p, "Difficulty", Config.Difficulty);
                SetEnum(p, "GameMode", 0);
                Set(p, "IsMultiplayer", true);
                // competitive: each player's own score
                SetEnum(p, "MultiplayerMode", 2);
                SetEnum(p, "MultiplayerScoreMode", 2);
                SetEnum(p, "ScoreMode", 0);
                Set(p, "WasMultiplayerEnabled", true);
            }
        }

        private static void Set(object o, string name, object value)
        {
            try
            {
                Game.Set(o, name, value);
            }
            catch (Exception e)
            {
                Detour.Log("setting " + name + ": " + e.Message);
            }
        }

        // An enum field by its number.
        private static void SetEnum(object o, string name, int value)
        {
            try
            {
                System.Reflection.FieldInfo f = o.GetType().GetField(name);
                if (f == null)
                {
                    Detour.Log("setting " + name + " not found");
                    return;
                }
                f.SetValue(o, Enum.ToObject(f.FieldType, value));
            }
            catch (Exception e)
            {
                Detour.Log("setting " + name + ": " + e.Message);
            }
        }
    }
}
