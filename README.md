# Rustedwall

Fond d'écran vidéo animé pour Windows 11, écrit en Rust. Une alternative ultra légère à Lively Wallpaper.

- Une vidéo en boucle par écran, décodée par la carte graphique (Media Foundation + Direct3D 11).
- Affichée derrière les icônes du bureau.
- Pause automatique quand une application a le focus, ou seulement en plein écran (jeux, vidéos), ou jamais.
- Environ 160 Mo de RAM pour deux écrans 1080p, 0 % de CPU en pause (Lively + mpv : environ 1,3 Go).
- Un seul fichier exe de 360 Ko, sans dépendance.

## Installer

1. Télécharge `Rustedwall.zip` dans la dernière [release](../../releases/latest).
2. Décompresse-le et double-clique sur `Installer.bat`.

Rustedwall est copié dans `%LOCALAPPDATA%\Programs\Rustedwall`, ajouté au menu Démarrer et lancé avec Windows.
Aucun droit administrateur n'est nécessaire.

Pour le retirer : `Desinstaller.bat` (tes vidéos et tes réglages sont conservés).

## Utiliser

Clique sur l'icône Rustedwall dans la zone de notification (en bas à droite) :

- **Écran 1, Écran 2…** : choisir la vidéo de chaque écran, ou « Aucun » pour revenir au fond Windows.
- **Tous les écrans** : la même vidéo partout.
- **Choisir un fichier…** : n'importe quelle vidéo du PC (elle est copiée dans la bibliothèque).
- **Mise en pause automatique** : quand une appli a le focus, seulement en plein écran, ou jamais.
- **Mettre en pause**, **Ouvrir le dossier des vidéos**, **Lancer avec Windows**, **Quitter**.

Relancer `Rustedwall.exe` (menu Démarrer) quand il tourne déjà ouvre ce menu.

Formats : mp4, mkv, webm, mov, wmv, avi, m4v (ceux que Windows sait lire). Une vidéo en 1080p consomme moins qu'une 4K.

## Fichiers

| Quoi | Où |
|---|---|
| Programme | `%LOCALAPPDATA%\Programs\Rustedwall\Rustedwall.exe` |
| Bibliothèque de vidéos | `Vidéos\Rustedwall` |
| Réglages | `%APPDATA%\Rustedwall\config.txt` |

## Compiler

```
rustup default stable-x86_64-pc-windows-gnu   # ou msvc
cargo build --release
```

L'exe est dans `target\release\Rustedwall.exe`. Pour une release, copier l'exe dans `installeur\` et zipper le dossier.
