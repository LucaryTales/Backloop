# Backloop

[English](README.md)

Fond d'écran vidéo animé et léger pour Windows 11, écrit en Rust.

- Une vidéo en boucle par écran, décodée par la carte graphique (Media Foundation et Direct3D 11).
- Affichée derrière les icônes du bureau.
- Se met en pause toute seule dès qu'une fenêtre est active, seulement en plein écran (jeux, films), ou jamais.
- Un écran caché par une fenêtre agrandie est toujours en pause, et tout s'arrête quand l'écran est éteint ou que l'économiseur de batterie est actif.
- Les vidéos remplissent l'écran sans être déformées (recadrage centré). Les écrans qui affichent la même vidéo partagent un seul décodeur.
- Environ 160 Mo de RAM pour deux écrans 1080p, 0 % de processeur en pause.
- Un seul exe de 360 Ko, sans dépendance.
- En français et en anglais, selon la langue de Windows (modifiable dans le menu).

## Installer

1. Télécharge `Backloop.zip` dans la [dernière release](../../releases/latest).
2. Décompresse-le et double-clique sur `Install.bat`.

Backloop est copié dans `%LOCALAPPDATA%\Programs\Backloop`, ajouté au menu Démarrer et lancé avec Windows.
Aucun droit administrateur n'est nécessaire.

Pour le retirer, lance `Uninstall.bat`. Tes vidéos et tes réglages sont conservés.

## Utiliser

Clique sur l'icône Backloop dans la zone de notification (en bas à droite de la barre des tâches). Si tu ne la vois pas, ouvre la flèche **^** à côté de l'horloge.

- **Écran principal, Écran 2…** : la vidéo de chaque écran. « Fond Windows d'origine » remet ton fond habituel.
- **Même vidéo sur tous les écrans** : une seule vidéo partout.
- **Autre vidéo du PC…** : n'importe quelle vidéo, copiée au passage dans ta bibliothèque.
- **Pause automatique** : dès qu'une fenêtre est active, seulement en plein écran, ou jamais.
- **Mettre en pause / Reprendre la lecture**, **Ajouter des vidéos**, **Lancer avec Windows**, **Langue**, **Quitter**.

Relancer `Backloop.exe` depuis le menu Démarrer quand il tourne déjà ouvre ce menu.

Formats : mp4, mkv, webm, mov, wmv, avi, m4v (ceux que Windows sait lire). Une vidéo en 1080p consomme moins qu'une 4K.

## Fichiers

| Quoi | Où |
|---|---|
| Programme | `%LOCALAPPDATA%\Programs\Backloop\Backloop.exe` |
| Bibliothèque de vidéos | `Vidéos\Backloop` |
| Réglages | `%APPDATA%\Backloop\config.txt` |

## Compiler

```
cargo build --release
```

L'exe est dans `target\release\Backloop.exe`. Pour une release, le copier dans `installer\` et zipper ce dossier.

Lance ensuite `target\release\Backloop.exe --embed-icon installer\Backloop.exe` pour mettre l'icône dans la copie (aucun outil en plus).
