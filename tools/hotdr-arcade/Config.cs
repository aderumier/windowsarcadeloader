// The arcade mode's settings: the payload's environment (hotdr.rs sets the computed ones).
using System;

namespace WAL.HotdArcade
{
    public static class Config
    {
        public static int Width = Int("WAL_HOTDR_WIDTH", 1280);
        public static int Height = Int("WAL_HOTDR_HEIGHT", 720);
        public static bool Freeplay = Int("WAL_HOTDR_FREEPLAY", 1) != 0;
        public static bool Crosshairs = Int("WAL_HOTDR_CROSSHAIRS", 1) != 0;
        // Difficulty: easy, normal, hard, arcade (0..3)
        public static int Difficulty = Choice("WAL_HOTDR_DIFFICULTY", new[] { "easy", "normal", "hard", "arcade" }, 3);
        public static int Lives = Math.Max(1, Int("WAL_HOTDR_LIFE", 5));
        public static int MaxLives = Math.Max(1, Int("WAL_HOTDR_MAX_LIFE", 5));
        public static int CreditsToStart = Math.Max(1, Int("WAL_HOTDR_CREDITS_TO_START", 1));
        public static int CreditsToContinue = Math.Max(1, Int("WAL_HOTDR_CREDITS_TO_CONTINUE", 1));
        // the game's Language (1 English .. 9 Chinese)
        public static int Language = Choice("WAL_HOTDR_LANGUAGE", new[] { "", "english", "polish", "japanese", "german", "spanish", "italian", "french", "russian", "chinese" }, 1);
        public static bool GreenBlood = Choice("WAL_HOTDR_BLOOD", new[] { "red", "green" }, 0) == 1;
        // the attract mode's sound (its music and videos)
        public static bool AttractSound = Int("WAL_HOTDR_ATTRACT_SOUND", 1) != 0;
        // seconds a continue waits
        public const float ContinueSeconds = 9.9f;

        private static int Int(string name, int fallback)
        {
            string v = Environment.GetEnvironmentVariable(name);
            int n;
            return v != null && int.TryParse(v.Trim(), out n) ? n : fallback;
        }

        private static int Choice(string name, string[] names, int fallback)
        {
            string v = Environment.GetEnvironmentVariable(name);
            if (v == null)
                return fallback;
            v = v.Trim().ToLowerInvariant();
            int i = Array.IndexOf(names, v);
            int n;
            if (i > 0 || (i == 0 && names[0] != ""))
                return i;
            return int.TryParse(v, out n) ? n : fallback;
        }

        public static string Describe()
        {
            return Width + "x" + Height + " freeplay=" + Freeplay + " crosshairs=" + Crosshairs + " difficulty=" + Difficulty
                + " lives=" + Lives + "/" + MaxLives + " credits=" + CreditsToStart + "/" + CreditsToContinue
                + " language=" + Language + " greenBlood=" + GreenBlood + " attractSound=" + AttractSound;
        }
    }
}
