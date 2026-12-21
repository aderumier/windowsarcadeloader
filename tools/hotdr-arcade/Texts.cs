// The arcade screens' texts, per game language (Config.Language: the game's Language enum).
namespace WAL.HotdArcade
{
    public static class Texts
    {
        public enum Id { Credits, Continue, FreePlay, GameOver, InsertCoin, InsertMoreCoins, Loading, PressStart, PressStartToSkip }

        // English, Polish, Japanese, German, Spanish, Italian, French, Russian, Chinese
        private static readonly string[][] table =
        {
            new[] { "CREDITS", "KREDYTY", "クレジット", "CREDITS", "CRÉDITOS", "CREDITI", "CRÉDITS", "КРЕДИТЫ", "点数" },
            new[] { "CONTINUE?", "KONTYNUOWAĆ?", "コンティニュー?", "WEITER?", "¿CONTINUAR?", "CONTINUARE?", "CONTINUER ?", "ПРОДОЛЖИТЬ?", "继续?" },
            new[] { "FREE PLAY", "GRA BEZPŁATNA", "フリープレイ", "FREISPIEL", "JUEGO LIBRE", "GIOCO LIBERO", "JEU GRATUIT", "БЕСПЛАТНАЯ ИГРА", "免费游戏" },
            new[] { "GAME OVER", "KONIEC GRY", "ゲームオーバー", "SPIEL VORBEI", "FIN DEL JUEGO", "FINE PARTITA", "FIN DE PARTIE", "ИГРА ОКОНЧЕНА", "游戏结束" },
            new[] { "INSERT COIN", "WRZUĆ MONETĘ", "コインを入れてください", "MÜNZE EINWERFEN", "INSERTE MONEDA", "INSERIRE GETTONE", "INSÉREZ UNE PIÈCE", "ВСТАВЬТЕ МОНЕТУ", "请投币" },
            new[] { "INSERT MORE COINS", "WRZUĆ WIĘCEJ MONET", "コインを追加してください", "WEITERE MÜNZEN EINWERFEN", "INSERTE MÁS MONEDAS", "INSERIRE ALTRI GETTONI", "INSÉREZ PLUS DE PIÈCES", "ВСТАВЬТЕ ЕЩЁ МОНЕТЫ", "请再投币" },
            new[] { "LOADING", "ŁADOWANIE", "ロード中", "LADEN", "CARGANDO", "CARICAMENTO", "CHARGEMENT", "ЗАГРУЗКА", "加载中" },
            new[] { "PRESS START", "NACIŚNIJ START", "スタートボタンを押してください", "START DRÜCKEN", "PULSE START", "PREMERE START", "APPUYEZ SUR START", "НАЖМИТЕ СТАРТ", "请按开始键" },
            new[] { "PRESS START TO SKIP", "NACIŚNIJ START, ABY POMINĄĆ", "スタートでスキップ", "START ZUM ÜBERSPRINGEN", "PULSE START PARA SALTAR", "PREMERE START PER SALTARE", "APPUYEZ SUR START POUR PASSER", "НАЖМИТЕ СТАРТ, ЧТОБЫ ПРОПУСТИТЬ", "按开始键跳过" },
        };

        public static string Get(Id id)
        {
            int lang = Config.Language - 1;
            string[] row = table[(int)id];
            return lang >= 0 && lang < row.Length ? row[lang] : row[0];
        }
    }
}
