# Official 1.8.1 assets the browser game uses

Everything the browser shows comes from the 1.8.1 build, fetched from the hosted paks. This is the list, so nobody
replaces one with a stand-in. To look any of them up locally: `cargo run --release --example inspect -- <path>` (or
`imports`, `matdump`, `levelplace`, `texpng`) in `webport/`.

## Front end

| what | asset |
|---|---|
| loading screen | `/Game/UI/Foundation/Textures/LoadingScreens/FORT_Load_BattleRoyale` |
| Battle Royale tile | `/Game/UI/Login/SubGameSelect/Textures/T_BattleRoyaleKeyArt` |
| Save the World tile | `/Game/UI/Foundation/Textures/LoadingScreens/FORT_Load_Atlas` |
| wordmark | `/Game/UI/Foundation/Textures/Logo/T-Logo-Wordmark-1024x256` |
| fonts | `/Game/Slate/Fonts/BurbankBigCondensed-Black`, `BurbankSmall-Black`, `-Bold`, `-Medium` (`.otf`) |
| weapon icons | `/Game/UI/Foundation/Textures/Icons/Weapons/Items/T-Icon-Weapons-SK-{Pick,MachineGun-01,Crusader,Vigilante}` (each item's SmallPreviewImage) |
| material icons | `/Game/UI/Fort_HUD/Icon_{Wood,Stone,Metal}` |
| build bar | `/Game/UI/Fort_QuickBar/Icon_Building_{Wall,Floor,Stair,Roof}` |

The mode screen is `/Game/UI/Login/SubGameSelect/SubgameSelectScreen`. Its labels ("BATTLE ROYALE", "SAVE THE WORLD",
"Signed in as:") are read from the widget's FText properties. The tile descriptions are what the content service sends
(`subgameselectdata`). Other strings come from `/Game/Localization/Game/en/Game.locres` (32,746 strings, legacy locres
layout): "Select Game Mode", "Ready Up", "Not Ready", "Last One Standing Wins", "Solo", "Locker", "Item Shop".

## Lobby

| what | asset |
|---|---|
| lobby level | `/Game/Maps/UI/Frontend_Lobby_Halloween` (chosen by `/Game/Maps/UI/Frontend_Lobby`, see `WEBPORT.md`) |
| camera | `Frontend_Lobby`, a `FortnitePartyBackdrop_Camera` in `/Game/Maps/Frontend`: field of view 35 |
| party spots | `PartyCharacterPlacementHelper` Player0..Player4 in `/Game/Maps/Frontend` |
| idle | `/Game/Animation/Game/MainPlayer/Menu/Old/Commando_Male_Idle` |

## Characters and animation

| what | asset |
|---|---|
| body, head | `/Game/Athena/Heroes/Meshes/Bodies/SK_M_Med_Soldier_04_ATH`, `/Game/Athena/Heroes/Meshes/Heads/SK_M_Med_Head_01_ATH` |
| skeleton | `/Game/Characters/Player/Male/Male_Avg_Base/Fortnite_M_Avg_Player_Skeleton` |
| clips | under `/Game/Animation/Game/MainPlayer/`: `Poses/Medium/Male/M_NoWep_Relaxed`, `Locomotion/Medium/Male/Jog/NoWeapon/M_Jog_NoWep_N_Core`, `Poses/Medium/Male/Crouch_NoWep_CMM`, `Parachute/Medium/Male/Skydive_HangGlider_Lean_Forward_Pose`, `Parachute/Medium/Male/Skydive_HangGlider_Glide`, `Menu/Old/Commando_Male_Idle`; sprint is the jog played 1.4 times faster |

## Match

| what | asset |
|---|---|
| island | `/Game/Athena/Maps/Athena_Terrain` and its streamed levels (`map-actors-1.8.1.json`) |
| bus | `Vehicle_Athena_Bus`, `_Apparatus`, `_Balloon_Full` |
| chest, ammo box | `TreasureChestLootTier1` and its searched mesh, `AmmoCrate` and its searched mesh |
| weapons (pickups) | `/Game/Weapons/FORT_Melee/Meshes/SK_Pick`, `FORT_Rifles/Mesh/SK_MachineGun_01`, `FORT_Shotguns/Mesh/SK_Crusader`, `FORT_Pistols/Mesh/SK_Vigilante` (each WID's PickupSkeletalMesh) |
| building | `/Game/Packages/PBW/{Wood,Brick,Metal}/L1/PBW_{W1,B1,M1}_{Solid,Floor,StairW,RoofC}` |
| minimap | the 1.8.1 minimap texture, north up, fitted to the coastline |

## Rules the engine follows to show them right

- Foliage materials paint grey leaf textures with their `Gradient_TopColor` / `Gradient_BottomColor`
  (`materials::apply_tint`); a texture that already has colour is left alone.
- Cooked water materials keep no colour, so water surfaces use a generated water texture (`materials::WATER_TEXTURE`).
- Nothing is drawn as a box once the build's meshes are streaming: a prop that has not loaded yet is simply not drawn,
  and the match loading screen waits for the character and the bus.
