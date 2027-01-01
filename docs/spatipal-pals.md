# SpatiPal pals: someone of your own

The owner, 2026-11-19, of a SpatiPal of his own making that stays his: it "should not include in
the spatiand source code... what can goes public is the documentation to have custom model", with a
figure that can "change appearance, clothes, hair, pose, animation", made on hemera and "simple
(not very high detail polygon) for fast 3d".

A **pal** is that: a folder the buddy makes, outside Spatiand's source, which SpatiPal becomes
when it is chosen -- a name it answers to, who it is, a figure that changes clothes and moves, a
voice, models of its own. Nothing of any pal is in this repository. This is how a pal is made, what
SpatiPal and the room do with one, and how one was made on hemera.

**Spati is a pal too: the built-in one**, since 2026-12-22 in the place of Pixel, the robot
Spatiand came with before (below). The owner, 2026-11-19, of Pixel: "I am thinking the pixel is one
pal... the any other custom figure... if installed... then become selectable... and each pal...
have it's own [voice] and personality". The built-in one is always there, first; every pal
installed is a choice beside it.

## What a pal is

| | |
|---|---|
| Where it is kept | `~/.config/spatiand/apps/assistant/pals/<folder>/`: the folder spatiand-sync shares between the buddy's linked machines, peer to peer, so a pal made on one is on all of them -- the Deck, the Mac, the Beam Pro. **A file over 64 MiB is not sent** (spatiand-sync's limit for a setting; 4 MB until 2026-12-16, a file over 512 KiB travelling in pieces): keep a figure under it, or copy it to each machine. |
| How it is chosen | SpatiPal's Settings, **Pal**: it steps through Spati (built in) and then each pal there is. The pal chosen is kept in `assistant.json` (`pal`: its folder, empty for the built-in one). |
| What it is | Its own name (the wake word), personality, figure and voice -- none of them the built-in one's -- and its models if it names them, over the AI card's. SpatiPal's own lines (start with the room, show its figure, speak answers, listen for its name, while the larger model thinks, go on in the last chat) are the same whichever pal it is. |
| Its settings | SpatiPal's settings window shows and changes the pal chosen: its name, personality and voice are written into its folder (below, "Its settings, in SpatiPal's window"). |
| None chosen, or not there | Spati, wholly (the owner, 2027-01-01: "count it as spati default pal"): Spati's name, figure, chats and memory folder (`pals/pixel/`), where none is chosen and where the one chosen cannot be read on this machine. That one stays chosen -- the settings say "Spati, as mira cannot be read" -- and is the pal as soon as its `pal.json` comes. `spatipal_core::pack::chosen` decides it, and `pack::counted` for a name alone. |
| Its chats | Its own. The chat list shows the chats had with the pal chosen; another pal's are not shown, and are still there when that one is chosen again. The built-in one's are those SpatiPal had with no pal before there were pals. |
| Private | `"private": true` keeps what is heard and said out of SpatiPal's log -- only how many letters there were is written -- and its window describes no chat to the room (dictation and the assistant read windows by their descriptions). |
| Where its words go | To the models on hemera, and nowhere else. Its persona is part of the system message of every turn. |
| On every platform | The same: SpatiPal and the room's figure renderer are the same code on the Deck, the Mac and the Beam Pro. |

## The folder

```text
pal.json      what it is called, its files, its voice and models; its figure's choices in words
persona.md    who it is
figure.glb    its figure (or a .vrm)
look.json     how it looks now: written by SpatiPal as it changes, so it wears the same tomorrow
moves/        the moves made for it from words, <name>.json each (make_move, below), and BVH
              animations given it (<name>.bvh: "Animations from BVH files", below); idle.json or
              idle.bvh there is how it stands when nothing else happens
poses/        the poses made for it from words, likewise, and BVHs to hold as poses
```

The folder and its files should be the buddy's alone (`chmod 700` the folder, `600` the files);
SpatiPal writes `look.json`, the moves and poses, and what its settings window changes that way,
and leaves the folder as it is.

### pal.json

Every field may be left out; one left out is the room's own, whatever the built-in pal was given.

| Field | |
|---|---|
| `name` | What it answers to and calls itself. None: its folder's name. |
| `persona` | A file in the folder (`persona.md`), read whole; or, when there is no such file, the words themselves. HTML comments (`<!-- ... -->`) in it are its maker's notes and are not given to the model. None: no more than SpatiPal's own first line. |
| `figure` | Its figure: a file in the folder. None, or one that cannot be read: Spati's, with all it can do (below). |
| `size` | Its figure's height against the room's usual, 0.5 to 3. The room draws a larger figure into a larger picture (512 pixels square to 1024), so it is as sharp. |
| `voice`, `described` | A voice from hemera's library by name, or one described in words, made into a library voice once (as the settings' is) so that every sentence is the same voice. None: the voice described in words of a SpatiPal never set up ("A cheerful, friendly contralto, low and gentle..."). |
| `model`, `large_model` | Its own everyday and larger models; the settings' when left out. |
| `private` | See above. |
| `signs` | `false` takes away the lights over its head (listening, writing down, thinking): for a figure whose own animations show what it is doing. |
| `options` | Its figure's options in words, by group, for its model: `{"outfit": {"dress": "a short black dress and heels"}}`. |
| `moves`, `poses` | Its animations in words: `{"wave": "a wave"}`. A move is played once, unless named in `loops`; a pose is held until another is chosen, or none, or the conversation is over (below). An animation in neither is offered as a move, unless it is one the room plays by itself (below). |
| `loops` | Its moves kept up, done over and over until another is chosen, by name: `["lambada", "salsa"]` (its dances). The rest of its moves are done once. |
| `faces` | Its expressions in words: offered to hold (a pout, a smirk). |
| `colours` | Its materials that may be given another colour, in words: `{"hair": "your hair"}`. |

Edited, a pal's files are read again within ten seconds, on whichever machine has it running; a
file that cannot be read just then (half synchronised) leaves the pal as it was.

### persona.md

Who it is, in its own second person ("You are ..."), as long as it needs. It comes after
SpatiPal's own first line -- "You are <name>, the buddy's assistant in Spatiand, a 3D desktop
seen through glasses" -- and before SpatiPal's own rules, which every pal keeps: speak in short
sentences, in the buddy's language, with no stage directions (`*smiles*`: its figure acts
instead), never code aloud; ask before closing a window, deleting,
sending or buying anything, or pressing Enter in a terminal (closing a window and Enter are held
by SpatiPal itself until the buddy says yes, whatever a persona says). Say how it uses its
figure: when it changes clothes, which moves fit which moods.

The everyday model is SpatiPal's small one unless the pal names its own; a long persona is read
once and kept by the server (the system message is the same every turn), so its length costs the
first answer only.

## Spati, the built-in pal

Spati is who SpatiPal is with no pal of the buddy's own: a small being made of cubes of light, with
Spatiand's glasses and colours and the eyes and the smile of SpatiPal's icon, one corner of its
head still a few loose cubes. The owner, 2026-12-22: "I am thinking we made a new default
assistant, neutral gender" -- so neither he nor she, in its shape, in its own words and in its
voice, which was chosen by measure: 60 descriptions said by hemera, and kept the one that speaks
midway between a man's pitch and a woman's (170 Hz; hemera's man at 135, its woman at 224).

- **Its figure is made by the room itself** (`crates/spatiand-figure/src/spati/`: its shape, its
  face, its moves), as a GLB in memory, read by the same reader as any pal's: no file, nobody
  else's work, no licence. It has a person's skeleton with short legs, so the poses in words, the
  moves made from words and a BVH all go on it; 23 animations and 17 expressions of its own; its
  loose cubes turn into what it is doing (an ear that opens as the buddy speaks, three cubes that
  hop as it thinks, a ring of them for the larger model, a magnifier, notes, an umbrella). What it
  offers its model is `spatiand_voice::figure::spati`, in the words of `pack.rs`'s `SPATI_MOVES`,
  `SPATI_FACES` and `SPATI_COLOURS`; a pal with no figure of its own has the same, in its own words
  where its `pal.json` gives them.
- **Its name, personality, figure and voice are SpatiPal's own settings** (`assistant.json`'s
  `name`, `persona`, `character`, `voice`, `described`; `crates/spatipal-core/src/pack.rs`,
  `Pack::built_in`). The figure is Spati's (`spati`) or a file in `assistant/characters/`; one of those
  that offers options or animations gets `appearance` as a pal's does, and a body `make_move`. Its
  models are the AI card's.
- **What it keeps as it is used** -- how it looks (`look.json`), its memory, the moves and poses
  made for it (`moves/`, `poses/`) -- is in a folder of its own, `assistant/pals/pixel/`, made the
  buddy's alone the first time something is kept there. That folder holds no `pal.json` (the
  definition is the settings'), and one put there is not read: `pixel` is never the folder of a pal
  installed. In code, each pal's folder is `Pack::dir`, its moves' `Pack::moves_dir()` and its
  poses' `Pack::poses_dir()`; `Pack::own_dir()` makes the built-in one's when first needed.

**Pixel, before it.** From its first day SpatiPal was Pixel, a robot of a few round shapes. Where it
was never changed -- no other name, personality, figure or voice chosen -- it is Spati with the
update, on every machine; what the buddy did choose is kept as it is, each by itself: a name of
their own, a personality, a voice, a figure (`store::since_pixel`, once, marked `built_in` in
`assistant.json`). The folder kept its name, `pixel`, and so did the room's for it and its everyday
chat's, so nothing it remembers and no place it was put is lost. To have the old name back, it is
typed in the settings, as any name.

## Its settings, in SpatiPal's window

The settings window shows the pal chosen, then SpatiPal's own lines:

| Line | The built-in one | A pal installed |
|---|---|---|
| Pal | "Spati (built in)"; pressed, the next pal | "Mira (pals/mira)"; "read-only" when its files cannot be written |
| Name (what it answers to) | the settings' | written into its `pal.json` (`name`) |
| Personality | the settings' | written into its persona's file -- `persona.md`, made for one that had none and named in `pal.json`; one given in `pal.json`'s own words is changed there -- its maker's notes (`<!-- -->`) kept before the words. A private pal's is not on show in the row ("Its own (private)"); pressed, it is there to change |
| Figure | Spati's or a file in `assistant/characters/`, stepped through | its folder's file, shown; pressed, where to change it |
| Voice, Voice described | the settings' | written into its `pal.json` (`voice`, `described`) |

A pal's `pal.json` is written back field by field: every other field kept as it was written, and
where -- `private`, `options`, the maker's own -- the one changed in its place, a new one at the
end. Files are written whole through a file beside them, the buddy's alone (`600`), and the folder
is left as it is. A pal whose folder or files may not be written (a folder made `500`, a
`pal.json` made `400`) says so when one of its lines is pressed and is shown, not changed. A
personality of several lines is shown in the one-line field with a pilcrow (`¶`) for each line
break, and put back so.

## The figure

A GLB, or a VRM (which is a GLB with a humanoid and its expressions). The room reads it itself
(`crates/spatiand/src/figure.rs`), the same way on every platform, and draws it facing the buddy
where it stands (below). glTF's way up: +Y up, facing +Z, metres. A VRM 0.x, which faces -Z, is
turned.

### Where it stands

The owner, 2026-11-19, of a figure drawn over the middle of SpatiPal's window: "The pal become too
center in screen." The room places it (`crates/spatiand/src/figure_place.rs`, the same on the
Deck, the Beam Pro and the Mac):

- **Beside SpatiPal's window**, while that window is on show in the view and the place beside it
  is in sight: in the room with the window, not with the head -- on the side of it away from the
  middle of the view and from the other windows (away from the pinned windows when neither says),
  its feet at the window's bottom edge, 0.42 of the window's height tall (times `size`, as tall as
  the window at most), never over it: kept clear of it by the figure's own width, its arms as they
  rest. It goes with the window when the window is moved or resized; the side it took is chosen
  again only once a moved window is still.
- **In a corner of the view** otherwise -- its window put away or out of view, the assistant used
  by voice, or the window so large that the place beside it is out of sight (SpatiPal's own, 1500
  by 1000, is 1.29 m wide at 2.2 m: with its frame it nearly fills a 40-degree view): low, on the
  side away from the pinned windows, about 15 cm tall at 1.35 m (times `size`), following the head.
  It never comes further in than the corner -- as much as 22% of the view's width and 42% of its
  height: a figure too large for that is drawn smaller there rather than moved towards the middle.
  A top corner is kept under the room's status line.
- **Where the buddy puts it**: pressed and dragged -- the head pointer or a pad, the room's press
  as a window's title bar is taken -- beside the window on any side, as far along it and as far
  from it as it is let go (out of the window by the nearest edge if let go over it), or, with no
  window beside it, to any corner of the view, the one nearest where it is let go. Remembered for
  each pal on that machine, in the room's `prefs.toml` (`[figure."pal:mira"]`, `[figure."pixel"]`:
  `beside` and `corner` each its own), and used again next time; **a double press** on it puts it
  back where it stands by itself (that one of the two).

SpatiPal tells the room which pal it is by the avatar's `character` (`pixel` for the built-in one,
`pal:<folder>`).

### Its skeleton

glTF skins: each vertex hangs from up to four joints, by its weights. The room poses the skeleton
and its graphics card moves the vertices, the same way on every one the room runs on ("What a
figure costs to draw", below). A figure with no animations stands as it was made, its skinned parts
where its skeleton at rest puts them. Parts not skinned, under a node an animation moves, move with
it rigidly.

### Its animations

glTF animations, by name, of nodes' translation, rotation and scale; step, linear and cubic
spline keys. Morph-weight animations are not played (the room moves the face itself).

**The room plays one by itself for what SpatiPal is doing**, named after its state, and blends
from one to the next over 0.3 s:

| State | When | Played, the first the figure has |
|---|---|---|
| `idle` | not listening | `idle` |
| `listening` | listening for its name | `listening`, `idle` |
| `checking` | a phrase being written, out of a conversation, to see if it starts with its name | `checking`, `listening`, `idle` |
| `attentive` | in a conversation: no name needed | `attentive`, `listening`, `idle` |
| `hearing` | the buddy speaking to it | `hearing`, `attentive`, `listening`, `idle` |
| `transcribing` | what they said being written down | `transcribing`, `thinking`, `idle` |
| `thinking` | the small model answering | `thinking`, `idle` |
| `pondering` | the larger model thinking | `pondering`, `thinking`, `idle` |
| `working` | doing something in the room | `working`, `thinking`, `idle` |
| `talking` | its voice being heard | `talking`, `idle` |
| `happy` | an answer just heard out | `happy`, `idle` |

So `idle` is the one every figure that moves should have. Every other animation is its own, for
its model to choose: a **move** plays once, then the figure goes back to its state's; a **pose**
loops until another pose, or none, is chosen -- while it talks, listens, thinks. A move asked for
in a pose plays, then the pose comes back. A name is matched in any case, and an exporter's
`Armature|wave` is `wave`.

**And for some kinds of work** (2026-12-22): `search` while it looks something up (a page, a file,
its memory, a service), `weather` and `music` for a request about those, told by its words in English
or Indonesian (`crates/spatipal/src/work.rs`). An animation of that name plays in the place of the
state's while it thinks, works and speaks of it; a figure without one does as for any other work.
None of the three is offered to its model as a move. **`wave`** is a move like any other, and is also
done when it is called by its name alone.

### Poses of its own

A figure with a person's skeleton can also be posed **in words, by its pal's model** (the owner,
2026-11-19: "if animation too complex, then pose") -- no animation needed for it. Its model names
the parts it moves and where each points, from its own point of view:

```json
{"left_upper_arm": "down, out, a little back", "left_forearm": "in, a little down, a little front",
 "head": "a little down, tilt right"}
```

- **The words** (`spatiand_voice::figure::aim`, read the same by SpatiPal and the room): `front`,
  `back`, `up`, `down`, `left`, `right`, `out` (away from its middle), `in` (across it), any of
  them `a little`. An upper arm points where its elbow goes, a forearm where its hand goes (or
  `straight`), a hand where its fingers go, a thigh where its knee goes, a shin where its foot goes
  (or `straight`); the head looks, and tilts (`tilt left`); the chest leans, and turns
  (`turn right`); a shoulder goes up, front or back. `relaxed` leaves a part to its animation.
  Words that point nowhere, or that say more than a way to point (a model thinking aloud in its
  call), are answered with how to say it.
- **The parts** (`BODY_PARTS`): `head`, `chest`, `left_`/`right_` + `shoulder`, `upper_arm`,
  `forearm`, `hand`, `thigh`, `shin`. **Which joints they are**: a VRM's humanoid, as it names its
  bones; any other skeleton found by its shape at rest, whatever its joints are called -- its feet
  the lowest joints either side, its hips where their legs meet, its spine the way up from there,
  its arms the branches reaching farthest out; of each limb the two longest bones in a row (an
  upper arm and a forearm past a collarbone; a thigh and a shin). A collarbone, when there is one,
  is a shoulder. Second Life's skeleton is found by its bones' names (`mPelvis`, `mShoulderLeft`,
  Bento's `mSpine1`-`4` in the spine): a fitted mesh's collision volumes (`L_UPPER_ARM`, `BELLY`)
  stand along its bones and would be read amiss by shape. A fox, a robot's arm, a figure with no
  legs: no body, and no poses of its own.
- **How the room turns them** (`crates/spatiand/src/posing.rs`): each bone the short way from
  where it points to where it is asked to; an elbow or a knee bends as a person's does, one way and
  only so far (150 degrees), the upper bone first turned about itself (up to 100 degrees at a
  shoulder, 45 at a hip) so that its hinge bends towards where the lower bone is to point; a lean
  of the chest shared along the spine, a look along the neck (most of it the head's). An arm
  pointed across the chest goes in front of it; a knee lifts no higher than a little above level.
  Over whatever animation is playing -- `idle`, `talking` -- for the parts it names; a move plays
  whole and the pose comes back after it; a change of pose takes 0.6 s.
- **Poses by name, made of words**, for a figure with a body: `hands_on_hips`, `left_hand_on_hip`
  and `right_hand_on_hip`, `arms_folded`, `thinking`, `shrug`, `left_hand_raised` and
  `right_hand_raised`, `arms_up`, `hands_behind_head`, `hands_behind_back`, `lean_in`, `point`,
  `look_over_left_shoulder` and `look_over_right_shoulder`, `right_hand_on_heart` and
  `left_hand_on_heart`, `look_up`, `look_down`, `head_tilt` (`STOCK` in
  `crates/spatipal/src/pack.rs`, each looked at from the front and the side; `hands_behind_back`
  from the back too). One of the figure's own animations of the same name is its own instead; a
  part it lacks is left out. Any other pose is made from words (below): the small model, given
  every pose by name and left to make its own part by part, chose the nearest name instead
  ("look up at the sky" over its shoulder), so it is told to take one of these only by its name,
  and is not given `own_pose` at all.

**A head much wider than its shoulders** (Spati's, a chibi avatar's) and the arms of a grown
person's pose do not go together: "arms up" put the elbows in the cheeks, "arms folded" the hands
in the chest. For such a figure -- its head at least 1.4 times as wide as its shoulders -- the room
keeps the elbows and the hands out of its head and its trunk, the short way
(`crates/spatiand-figure/src/clear.rs`, 2026-12-22), in the poses of words, the moves made from
words and the BVHs; its own animations are played as they were made. A figure of a person's build is
never touched by it: its hands go to its face and its hips as they are meant to.

### Its options

**A node named `group=option` is one of that group's options, with everything under it**:
`outfit=dress`, `outfit=jeans`, `hair=bob`, `hair=long`. The room shows only the option chosen of
each group, and a group's first (in the scene, parents before children) until one is chosen.
Several nodes may make up one option, and Blender's way of keeping names apart (`outfit=dress.001`,
always three digits) is the same option; a node of no group (the body, the eyes) is always there.
An option that is nothing -- no hat -- is an empty node: `hat=none`. A group named `move`, `pose`
or `face` is not offered (those are the tool's own words).

### Hair that swings

**Bones named `hair...` swing** (and VRoid's secondary bones, `J_Sec_...`): the room makes each a
spring (`crates/spatiand/src/sway.rs`, after the body is posed, the same on every platform), so
hair follows a turn of the head a moment late and settles where its animation puts it (the owner,
2026-12-16: "Animation for the hair"). Each bone's end keeps going as it was going, slowed, and is
drawn back to where the animation has it, never further than 34 degrees from there; a bone keeps
its length, and a chain's later bones move with its first. Only skeleton bones swing (a mesh named
`hair=bob` is no bone), only from the figure's own animation -- carried round the room, it does not
swing -- and a picture held at one moment (`time`) shows the animation as it is. A chain of two
bones down the back, two each side and two between is enough for hair to the shoulders: weight its
hair by how far down it is (its head's at the top, the chain's first bone, then its second) and
shared between the chains either side of it; a fringe stays with the head.

Options can be whole looks, each a mesh of the figure in other clothes and hair, or parts over one
body: a body always there, clothes and hair in groups of their own -- a doll, dressed (the owner,
2026-11-19: "the body is naked... can be dressed... concept like second life avatar"; "dont
hide... but at layer"). Clothes made for the body and fitted to it, each with its own weights,
move with the skin; a few millimetres between them keep the skin from showing through, so nothing
of the body need be hidden or cut away (below).

### Its face

A VRM's expressions, by VRM 1.0's names (0.x's are read under them: `joy` is `happy`); a plain
GLB's morph targets by their own names -- what Blender calls shape keys, which it exports as the
mesh's `extras.targetNames`. The room moves `blink` now and then, `aa` and `oh` while its voice is
heard, `happy` after an answer, `relaxed`, `surprised` and the looks (`lookUp`, `lookDown`) with
the states. Any other can be held, as its model asks (`faces` in `pal.json`): it is worn **in place
of** the state's own `happy`, `relaxed` or `surprised`, not on top of it, while the looks, the lids
and the spoken mouth go on (since 2026-12-22; the targets are added up, and two faces at once are
neither: Spati, dancing while it was not listening, lost its eyes). A move played once is made with
its eyes open, though not listening they are half shut. A MakeHuman body gets its faces from
MakeHuman's own expression units (below).

### Its colours

A material may be given another colour by its name: the colour takes the place of the material's
own, tinting a picture on it as glTF's base colour does. Offered to its model only for the materials
`colours` in `pal.json` names. Several materials may share a name, and Blender's way of keeping
names apart (`hair.001`, three digits) is the same name: a doll's three hairstyles, each its own
picture, are all its `hair` (`spatiand_voice::figure::material_name`). A colour cannot lighten a
dark picture: a material meant to be recoloured is best plain, or its picture grey -- only its
light and shade -- with its own colour as the material's base colour, which a colour asked for
then takes the place of (as the doll below).

### What its maker may say in the file

glTF's `extras` (Blender's custom properties, exported with "Custom Properties" ticked), each left
out by most figures; Spati's own are made with them:

| On | Key | |
|---|---|---|
| a mesh | `loose`: true | It flies about the figure and is no part of it: not counted in how tall the figure is. Keep it within a quarter of the figure's height over the head. |
| a mesh | `overrideBlink`: `["happy"]` | Faces that shut the eyes themselves: no blink over them (a VRM's `overrideBlink` is read too). |
| a material | `glow`, `gloss`: 0 to 1 | How much of its colour it shows with no light on it, and how brightly the light is seen in it. |
| a material | `closed`: true | Its surfaces have no holes and are seen from outside alone, so that their inner sides need not be drawn: a little quicker. Never for a face: targets added up can turn a patch over, and it is gone. Every other surface is drawn from both sides, a skirt being one surface thick. |
| an animation | `face`: `"happy"` | The expression it is done with. |
| an animation | `quiet`: `"attentive"` | For `hearing`: the animation it is while the buddy says nothing. The room goes from that one to this as their voice is louder (Spati's ear opens so). |

### Not read

Draco and meshopt compression, KTX2 and Basis pictures (drawn white), glass
(`KHR_materials_transmission`, drawn opaque), data outside the file, more than four joints to a
vertex, morph-weight animations. Pictures are made at most 1024 pixels across. Sparse accessors
(Blender's shape keys) are read since 2026-11-19; before, they were taken as zeroes.

## What its model can do with it: `appearance`

When a pal's figure offers anything, its models get a tool, `appearance`, made from the figure
itself (`spatiand_voice::figure` reads what a GLB offers, for SpatiPal and the room alike) and the
words in `pal.json`: one choice per group of options (`"outfit": "dress"`), `move`, `pose` (or
`none`; for a figure with a body, the poses made of words too), `own_pose` (a pose of its own, as
above; its parts named in its description rather than as the schema's properties: hemera holds a
call to its schema, and llama.cpp holds an object's properties to the order they are listed in,
which put a forearm out of reach after its upper arm), `face` (or `none`), and
`<material>_colour` (`#rrggbb` or a common colour's name). The
tool's description says to use it when the buddy asks, or when the pal feels like it, and to say
so in its own way. Each turn the buddy's words come with how it looks now ("[How you look now:
outfit dress; holding the pose hand_on_hip.]"), so it knows what it is wearing. A choice that is
not there is answered with the ones that are, for the model to choose again.

SpatiPal keeps the look in `look.json` and tells the room, through `spatiand_assist_v1`'s `avatar`
(the protocol's notes, `crates/spatiand-proto/protocol/spatiand-xr-v1.xml`, have its fields).

**A pose and a face are for the conversation; what it wears is kept.** A model takes a pose for a
moment and seldom lets it go: one held "head up, chest a little back" from 19 November, kept in
`look.json` from start to start, and four days later its buddy asked "why I feel the model looks
to top.. not to me..." (2026-11-23). So a pose (by name, of words, or of its own) and a face are
let go by SpatiPal itself once nothing has been asked of the pal, and it has said and made nothing,
for ten minutes (`pack::HELD_FOR`; `Pal::tend_pose`, `Pack::rest`): the figure stands as it does by
itself again, facing the buddy. A SpatiPal just started counts from when `look.json` was last
written, so a pose from another day is let go at once. Outfit, hair and colours stay as they are.

## Moves and poses made from words: `make_move`

For a figure with a body, its models also get `make_move` (`crates/spatipal/src/moves.rs`; the
owner, 2026-11-19, of hemera's motion model: "build the Spatiand side"): anything a person's body
can do that is not one of its moves or poses -- a cartwheel, a bow, kneeling, standing on one leg
-- is made by hemera from words and kept, to be done again by its name.

| `kind` | | Kept as |
|---|---|---|
| `move` | done once, now; then it stands as before | `moves/<name>.json` |
| `pose` | a position held until another, or none -- its words say how it is while in it, not how it gets there | `poses/<name>.json` |
| `idle` | a quiet loop, how it stands whenever nothing else happens | `moves/idle.json` |
| `forget` | lets one it made go, by its name | -- |

- **The words** are hemera's HY-Motion's: one or two actions of "a person", in English, only the
  body ("a person kneels on one knee", "a person spins around twice with both arms out"); 1 to 10
  seconds, 3 or 4 by default. Each file keeps the words and the seed, which make it again exactly;
  80-300 KB each, synchronised with the pal.
- **Made** in about 7 s; 35-45 s more when hemera has first to load its model (21 GB, unloaded
  after ten idle minutes). The tool answers at once that it is not ready yet and that the pal will
  do it by itself the moment it is, and to answer in character that it is about to: told only to
  say something meanwhile, a 4B said "there you go" 45 s before the move came; told "then you do
  it", both models acted it out at once ("I'm standing on one leg now", "... there! Did you see
  that?"). Now: "Hold onto your virtual seats", "One second, I'm learning that spin!"
- **Done** as it comes: a move played once, a pose held (and kept in `look.json`), an idle the
  figure's from then on. Several may be made at once, each done as it comes. A pose still being
  made is not taken once another pose or move is asked for after it, or another pose taken -- it
  is kept, to take by its name later ("Actually no, just put your hands on your hips": the pose
  asked first came 7 s later, and was kept, not taken). Let go of while it is made, it is not kept.
  Made for a pal no longer in the room, it is kept for that pal and not done.
- **Not made again**: a name it has already -- its own, the figure's, a pose by name -- is done at
  once, and so is the only one whose name has all the words of the name asked ("hips":
  `hands_on_hips`). After one move was made, the small model made the next it was asked for the
  same way, though it was one of its poses.
- **Played by the room** (`crates/spatiand/src/motion.rs`) as the figure's own animations, made
  from the motion -- SMPL's 22 joints onto the body the room finds in the figure (above): each
  limb first brought from its rest to where it points in a T-pose, then turned as the motion turns
  it; the body and head as they are; a hand with its forearm (the motion has no fingers); the hips
  moved by the figure's leg over SMPL's, within half a leg of where it stands. A move fades in and
  out as the figure's own do, and a pose of words lies over it. A made one of the same name as the
  figure's own is the one done.

`appearance`'s moves and poses list the ones made ("a move of your own, made from words"). Every
turn's note tells the model that its body can do anything asked of it, by one of its moves or
poses or a new one made with `make_move`, never "I cannot": told only by the tool's description,
the small model still refused a backflip.

## Animations from BVH files

The owner, 2026-11-20, of Second Life's animations: those "whose licence allows it". Inside SL an
animation's "full permission" lets it be copied in SL only: Linden Lab's viewer policy (section
2.b) lets a viewer export only what its user made, full permission or not. Outside SL, animations
pass around as BVH files, many of them free to use: CMU's motion capture (2,548 motions, "free for
use in research and commercial", converted to BVH by Bruce Hahne with no further restriction),
packs sold with a licence for use anywhere, one's own. A BVH put in a pal's folder is one of its
animations:

- **A move kept up (2026-12-17).** The owner: "seems cannot play looped" -- a dance played once and
  she stood still. Besides `move` (once), the appearance tool offers `keep_doing`: one of its moves
  done over and over until a pose, another move, or `none` is chosen. It is held as a pose is, by
  its name (`look.pose`, kept in `look.json`), and the room loops any animation named as a pose.
  Where an animation's end is not its start (a dance cut from a longer recording), the room blends
  from the end into the start over half a second each time it starts over (`LAP_FADE_S`), instead of
  jumping; one that loops of itself (end and start within 0.05 rad a joint, 1 cm) is not blended.
- **A body with no animations stands at ease (2026-12-17).** Someone's own human avatar, as made,
  has no idle of its own, and stood in the pose it was bound in, arms held out. The owner: "When
  people put the human avatar, it should just work". The room now gives a body (one it finds arms
  in) that has no animation for what it is doing its arms down by its sides, a little forward
  (`AT_EASE` in `avatar.rs`, words read by `crate::posing`); a pose asked for, a move or its own
  animations take over as before. (Pixel had no such body.) Checked on a made-up
  MakeHuman man with no animations: SpatiPal's word poses (arms folded, hands on hips, thinking,
  hand on heart, shrug, point, arms up, hands behind the head) and a CMU dance came out right.
- **One field for the body (2026-12-17).** The owner: "you make animation and pose on different
  state.. make things more complex". The appearance tool's `move`, `pose` and `keep_doing` were
  one field each; its model filled every field it was offered, `pose` last (hemera keeps a call's
  keys in alphabetical order), and a pose of `none` beside `keep_doing` undid the dance just begun
  -- asked to dance, she danced some times and not others (the Mac's log, 12-17). Now there is one,
  `body`: any of its poses or moves, or `none`. A pose is held; a move named in pal.json's `loops`
  is kept up (the room loops it as a pose); any other move is done once, and it goes back to what
  it held. The three older fields are still read alone (a model told of them may still write
  them); beside `body`, `body` wins. make_move's answers say `appearance, body NAME`.
- `moves/<name>.bvh` is played once, as a move; `poses/<name>.bvh` held, looping, as a pose;
  `moves/idle.bvh` is its idle. The name is the file's, in small letters with `_` for spaces
  (`Happy Dance.bvh` is `happy_dance`); `moves` and `poses` in `pal.json` give it words for its
  model (`{"happy_dance": "a little happy dance"}`), else it is "a move you were given". A move
  made from words by the same name is the one played. They are the buddy's: `make_move`'s forget
  never takes one away, nor does anything else in SpatiPal write there.
- **Read by the room** (`spatiand_voice::bvh`), the same on every platform, and played as hemera's
  motions are (above). Its joints are found by their names -- CMU's and Mixamo's (`LeftUpLeg`,
  `LeftArm`), Second Life's (`mHipLeft`) and its BVHs' (`lThigh`, `lShldr`), Unreal's (`thigh_l`),
  3ds Max's biped (`Bip01 L Thigh`), Rigify's (`thigh.L`) -- and by its shape at rest when its
  names say nothing; a part it lacks (a toe, a collarbone, a third spine joint) turns with the joint
  above it. By name first: CMU's collarbones are longer than its forearms, and the shape alone
  took a collarbone for an upper arm. Its frame is brought to the motion's own: +Y up (a +Z-up
  file turned), its own left at +X by its joints' names, facing the buddy at its first frame,
  standing on its lowest foot joint and starting where it stands (the figure goes no further than
  half a leg from its place). Over 30 frames a second it is thinned to 30 (CMU's are 120); a first
  frame of the skeleton at rest -- an SL BVH's reference for its importer -- is left out.
- What a BVH cannot say: fingers and faces as a figure's own (CMU's have none; SL's Bento fingers
  are read as joints but the room moves a hand with its forearm), and feet planted (a figure of
  other proportions slides a little).

## Making a figure

Any GLB or VRM that keeps to the above. Three ways:

- **By hand in Blender**: a body and an armature, clothes and hair as objects named
  `outfit=...`, `hair=...`, each with an Armature modifier; one action per animation (`idle` and
  the states', then its own); shape keys for the face. Export as below.
- **VRoid Studio and the like** make VRMs with expressions and spring bones (their secondary
  bones, `J_Sec_...`, swing with the room's own spring, above, not the VRM's settings). A VRM's licence is in its meta (`VRMC_vrm.meta`,
  0.x's `meta`): many forbid violent or sexual use, or use by anyone but their author.
- **A doll from MakeHuman**, in Blender: one body, clothes and hair fitted over it as layers,
  MakeHuman's own faces, colours that change. How one was made so on deepmagpie, 2026-11-19 and
  20, is below ("A doll from MakeHuman").
- **On hemera**, from words to a picture to a mesh, then Blender. How one figure was made so, on
  deepmagpie on 2026-11-19 -- five looks, each with its own clothes and hair, 32 animations, one
  3.5 MB GLB (a mesh a look, its clothes part of its skin: replaced by a doll the same day):

### From hemera

1. **A picture of each look**, from words: `POST /v1/images/generations` with
   `qwen_image_2.1_turbo_int8_convrot`, 768 x 1344, about 25 s each once loaded. The same words for
   the figure in every one, then that look's clothes and hair, and **the same seed**: the figure
   stays itself. Words that ask for what a mesh and a skeleton need: "full-body 3D render ... a
   semi-realistic game character, standing in an A-pose with arms angled down and slightly away
   from the body, palms toward the thighs, feet a little apart, facing the camera, front view, the
   whole body in frame ... plain light grey background, soft even studio lighting, no shadows".
   Editing the first picture into the others (`/v1/images/edits`, the same model) kept the face
   but mottled the skin and the background, at 8 steps and worse at 16: not for meshes.
2. **A mesh of each picture**: `POST /v1/3d/generations` (multipart: `model`
   `trellis_2_int8_convrot`, `texture` `vertex`, `image`), polled at `GET .../{id}` and fetched
   from `.../{id}/content`: about 140 s, 700 000 faces with colours on their vertices, 21 MB. Of
   hemera's three families TRELLIS.2 has the cleanest shape and the best colour; it followed the
   picture closely, arms clear of the body and legs apart. Afterwards
   `POST /hemera/api/models/stop` for the image and 3D models: hemera keeps what it loads.
3. **Low-poly, in Blender** (5.3, `blender -b --python`):
   - Each mesh scaled by **its body's height, not its hair's**: the tip of the nose (the front-most
     point of the head) at 0.925 of it -- a high ponytail made one mesh 7% taller than its body, and
     scaled by its whole height that look's body came out smaller than the others'.
   - A voxel remesh (the height / 280) makes one closed surface; then it is **closed**: swollen by
     12 mm, remeshed (/ 240), shrunk back, remeshed. Without that, thin parts -- loose knit, a
     messy bun's strands -- came out as sheets with up to a thousand tunnels through them, which
     stopped the decimator thousands of triangles short and shattered the unwrap into three
     thousand islands that bled into each other in the picture (a coarser remesh alone made more
     tunnels, not fewer). Closed, the worst look had 3 tunnels and 277 islands. Specks under 1%
     go.
   - Decimated to 5500 triangles; Smart UV Project at 89 degrees (few seams: each one splits the
     vertices along it); its vertex colours baked onto a 1024-pixel picture (Cycles, an Emission
     shader from the Color Attribute, selected to active, a 2 cm cage). Each look one object,
     named `outfit=<look>`.
4. **A skeleton for each look**, from its own shape -- heels, a bun and arms held a little otherwise
   put the joints elsewhere: joints at a person's proportions of the height (pelvis 0.50, waist
   0.58, ribs 0.67, neck 0.82, skull 0.885, shoulders 0.81), each arm along the line from its
   shoulder to the farthest point of its hand (elbow 0.42 of the way, wrist 0.76), knees and
   ankles from the legs' cross-sections. Depth is the middle of the body's front and back there --
   not a median of its points: a decimated mesh keeps more of them where it has more detail, its
   front, which put the spine in the belly. Bound with automatic weights, at most four joints to a
   vertex.
5. **Its animations, as poses in the figure's own frame**: each bone turned from where it stands
   at rest so that its end goes towards the figure's front, its back, up, down, out or in, or turned about
   itself -- the same words for both sides, mirrored -- so one set fits every skeleton. An arm
   raised to the side bends its elbow forwards; turned out first, upwards (a wave). Each
   animation one Blender action, keyed into a slot for each skeleton; a loop ends where it began.
   A morph target `aa` lets the jaw down a little, which the room moves while the figure talks.
6. **Exported**: GLB, pictures as JPEG at 82, `export_animation_mode='NLA_TRACKS'` -- each action
   an NLA track of its name on every skeleton, so each animation moves all of them (with several
   armatures, `'ACTIONS'` exports each one's active action only: one animation) -- sampled every
   fourth frame at 30 fps, deforming bones only, no vertex colours. Blender writes shape keys as
   sparse accessors, which the room reads.

Size, against spatiand-sync's 4 MB: five skeletons' animations were 1.6 MB of the 3.5, the
pictures 0.8, the meshes the rest. A sixth look wants fewer frames (`export_frame_step`) or
triangles.

The scripts for that figure are its owner's and are not here; the steps are all there is to them.

### A doll from MakeHuman

The general parts of the script that made it are the **pal builder kit**, `tools/pal-kit/` --
settings, steps and a made-up sample pal in `docs/pal-kit.md`.

[MPFB](https://static.makehumancommunity.org/mpfb.html) 2 (MakeHuman's Blender extension; 2.0.18
in Blender 5.3 on deepmagpie), its body and its assets -- clothes, hair, brows, lashes, eyes,
skins, made for its body, each with its own fitting and weights -- scripted with
`blender -b --python`. The steps:

1. **The body**: `HumanService.create_human()`, its shape by macros
   (`HumanObjectProperties.set_value`: gender, age, muscle, weight, height, proportions, the
   ethnic mix...) and `TargetService.reapply_macro_details`; a skin
   (`HumanService.set_character_skin`, `GAMEENGINE`); the **`game_engine` skeleton**
   (`HumanService.add_builtin_rig`): 53 bones, `pelvis` up `spine_01`-`03` to `neck_01` and
   `head`, `clavicle`/`upperarm`/`lowerarm`/`hand` and fingers, `thigh`/`calf`/`foot`/`ball`,
   which the room finds a body in by its shape.
2. **Layers**: eyes, brows, lashes, then each hairstyle and each outfit's garments,
   `HumanService.add_mhclo_asset(..., subdiv_levels=0)`, their Subdivision modifiers taken off;
   each object named `hair=<style>` or `outfit=<look>` (several garments of one look are
   `outfit=<look>.001`, `.002`...); an empty `outfit=none`. Each garment pushed out along its
   normals by **4 mm**: fitted exactly, the skin showed through where it bends. **Nothing
   hidden**: MPFB hides the body under clothes with Mask modifiers by its delete-groups; they are
   taken off, so every outfit -- and none -- is over the whole body.
3. **Made lighter**: the targets baked (`TargetService.bake_targets`), helpers taken off
   (`ExportService.bake_modifiers_remove_helpers`), the body decimated to half (6700 vertices)
   before it is rigged further; layers as they are.
4. **Faces from MakeHuman's expression units**, which MPFB ships as targets
   (`targets/expression/units/<african|asian|caucasian>/`): an eye closed, opened or narrowed, the
   brows up, down or in, the mouth open, its corners pulled, pursed, pushed out, pressed... --
   sculpted for this body. Each is read on the whole body, before it is made lighter
   (`TargetService.load_target`, then the shape key's distance from the rest), blended by the
   body's ethnic mix as MakeHuman blends them. Each face is a mix of units, made a shape key of the
   lighter body vertex by vertex from **the four nearest of the whole body's that face the same
   way**, by nearness -- and of the brows and lashes, which lie on the skin, from the nearest.
   From the nearest alone, where the lips meet (the upper's inside facing down, the lower's up, a
   hair apart) an open mouth grew fangs, and a kiss creased the cheek. The faces made:
   `blink` (both eyes closed), `aa` (the mouth open), `oh` (open and pursed), `happy`, `relaxed`,
   `surprised` -- the room's -- and `smile`, `grin`, `wink`, `pout`, `kiss`, `angry`, `sad`,
   `eyebrow_raise` to hold. A new shape key from the rest shape (`from_mix=False`): MPFB pins the
   last made, and from the mix the second took the first in whole. Made by hand instead -- a jaw
   turned about a hinge placed by the head bone, lids turned about the eyes -- the mouth bent the
   cheeks (the game skeleton's head bone is not where the old figure's was) and the lashes tore
   from the lids.
5. **Materials, simply**: the base colour's picture and transparency where it is cut out (hair,
   brows, lashes, as PNG); everything else opaque (JPEG); no normal maps; pictures 1024 pixels at
   most for the skin, 512 for clothes, 256 for hair (a picture's size is 0 until it is loaded:
   load it before scaling it). **Colours that change**: each hairstyle's material named `hair`,
   each garment's by what it is (`dress`, `top`...; `pal.json`'s `colours` say which); its
   picture made grey (its light, against its brightest 5%), its average colour -- times a tint
   the outfit asks for -- the material's base colour, through a Mix node set to Multiply, which
   the exporter writes as glTF's base colour factor. It looks as it did; a colour asked for
   takes the place of the base colour.
6. **Animations**: each a Blender action of poses in the figure's own frame (as with the figure
   from hemera, below), every animation an NLA track of its name.
7. **Exported**: GLB, `export_animation_mode='NLA_TRACKS'`, `export_frame_step` 4, deforming
   bones only, no vertex colours, `export_morph=True`, **`export_morph_normal=False`** (the room
   moves only the positions; the normals were half the faces' bytes); Blender writes shape keys as
   sparse accessors -- only the vertices they move -- which the room reads.

Size, against spatiand-sync's 4 MB: 3.9 MB for one body, three hairstyles, six outfits of one to
three garments, 32 animations and 14 faces -- the pictures 0.8 MB of it, the faces 0.1. Blender's
own start (a cube, a camera, a light) is deleted first: it was exported with the doll.

## Trying one

- **A made-up figure to pose**: `blender -b --python tools/mannequin.py -- /tmp/mannequin.glb`
  (`--idle` for one with an `idle`): a mannequin on a person's skeleton, its own left orange and
  its right blue, a red nose where it faces. In the snapshot room, `"pose": {...}` as above, and
  `turn` (degrees, a test's) to see it from the side.

- **A figure alone, in the snapshot room**: `SPATIAND_FIGURE` takes what `avatar` takes, and
  `time`, which holds every animation, its blinking and its mouth that many seconds in, for one
  picture of one moment (it blinks at 0.05, and its eyes are open at 1):

  ```text
  SPATIAND_BACKEND=snapshot SPATIAND_SNAPSHOT=/tmp/f.png SPATIAND_VIEW=world SPATIAND_HMD=null \
  SPATIAND_INPUT=off SPATIAND_FIGURE='{"state":"talking","path":"/path/figure.glb",
  "options":{"outfit":"dress"},"pose":"hand_on_hip","time":0.5,"size":1.6}' spatiand
  ```

  The log says what the figure has: `avatar: ... read: N parts, ..., N joints in N skins,
  expressions [...], animations [...], options [...]`.
- **SpatiPal with it**: in the snapshot room with its own folder of settings
  (`SPATIAND_APPS_CONFIG`), the pal copied into its `apps/assistant/pals/`, `pal` set in its
  `assistant.json`, SpatiPal run as the room's client (a file named `spatipal`) and asked by
  `SPATIAND_STEPS` (`type:`, `key:28`, `wait:`). Its log says `pal <folder>: N groups of options,
  N animations, N expressions`, and `brain: appearance(outfit, move) -> ...` when its model used
  the tool.
- **Where it stands**, in the same room: `size:1000,700` makes SpatiPal's window small enough to
  have the figure beside it in sight, `SPATIAND_SNAPSHOT_PITCH=4` looks a little down to its feet,
  `SPATIAND_CLOSE=1` closes the window (the figure goes to its corner, SpatiPal switched on staying).
  `figure:du,dv` presses the figure where it stands and drags it that far across and down the view
  (fractions of it), `figure:u0,v0,u1,v1` from one place to another, `figureback` is a double press
  on it -- through the same calls each backend makes, kept in the room's `prefs.toml` as a session
  keeps it. The log says `figure: drawn N m away, N m tall, its middle at ...` and, for a drag,
  `figure: let go at ...: ("pal:<folder>", Put { beside: ..., corner: ... })`.
- **Its model's choices, against hemera**: `cargo test -p spatipal -- --ignored --test-threads 1
  appearance` asks the small model, with a made-up pal and SpatiPal's own system message and
  tools, to change its clothes and twirl, and to get into its pyjamas (2026-11-19, `neohorse-1:4b`:
  `appearance({"move":"spin","outfit":"dress"})` and `appearance({"outfit":"pyjamas"})`, 1.5 s).
  The same way: `own_pose` (eleven poses asked for, by name or to be made), `make_move` (moves,
  a pose, an idle, a forget, and what it says while one is made), `body_is_quick` (what it is
  asked to do with its body, and in the room, goes to the quick model, or the quick model is
  already doing it), `does_the_next` (having done one thing with a tool, it does the next with
  one too). `SPATIPAL_TEST_MODEL=Qwen3.8:27b-q3` for the larger model.

## What was checked (2026-11-19)

**Poses of its own**, on deepmagpie:

- The skeleton found by its shape: a person in an A-pose and in a T-pose, the same with every joint
  named `joint`, one turned to face -Z as a VRM 0.x is, a VRM 1.0's humanoid by its names; a chain
  of sixteen and a person one arm short are no body (`cargo test -p spatiand-voice figure`). The
  words read and refused as above.
- The room's turns: an upper arm up, an elbow bent forwards and a wave's arm, straightened; hands
  on hips landing at the waist's sides; an arm across the chest going in front of it; the head's
  look and the chest's lean; a knee bent backwards and not lifted over the hip; a VRM 0.x's own
  left (`cargo test -p spatiand --bin spatiand posing::`).
- Each pose by name, and others (a hand on the heart, a knee raised, looking up and left), on the
  mannequin in the snapshot room, from the front and the side, still and over its `idle`.
- The figure of five looks made on hemera above: `95 joints in 5 skins, 5 bodies to pose` -- the
  room's log, read for that line alone; how a pose looks on it has not been looked at.
- **Its models' poses, against hemera** (`cargo test -p spatipal -- --ignored --test-threads 1
  own_pose`, eight requests; `SPATIPAL_TEST_MODEL` for another model): `Qwen3.8:27b-q3` chose the
  pose by name for each it has (1.3 s, once loaded; 33 s the first) and made its own of the head
  for the sky. `neohorse-1:4b` made all eight in under 3 s -- but made hands on hips of its own
  rather than by its name, and wrote "on heart" for a hand: two of eight answered with how to say
  it. Before the parts were named in words, both models' poses stopped at their first arm (the
  schema's order, above). Not yet: the small model kept to the poses by name, with poses of its own
  the larger model's.

On deepmagpie, in the snapshot room (no glasses):

- The skeletons of Khronos' Fox and CesiumMan posed by their own animations (the Fox's `Walk` at
  two moments, CesiumMan's unnamed one by its name, `animation 0`), and CesiumMan standing at rest
  with no `idle`; the lights over a figure's head now over it, not at its neck (they were drawn at
  the robot's chin height before).
- The figure of five looks made on hemera as above: `5 parts, 5 pictures, 95 joints in 5 skins,
  expressions ["aa"], 32 animations, options [outfit: 5]`; each look shown alone as chosen, a held
  pose (a hand on the hip, arms crossed) and a state's (talking) at size 1.6.
- **SpatiPal with that pal**, typed to in the snapshot room: its window and name the pal's, its
  chat kept as the pal's; "Put on your dress and give me a twirl" routed to the small model (0.4
  s), `appearance(move, outfit)` in 0.6 s, its first words 0.8 s into the turn, the dress on the
  figure and in `look.json`; "It's late. Get comfortable." -- it chose its night clothes itself;
  "Now show me how you sulk." -- arms crossed, held.
- What those turns found, fixed: the small model's routing sent a change of clothes to the larger
  model (a 27B, which then had to load) -- the routing prompt now counts changing its own figure
  as quick, and six such requests went to the quick model three times in three; a reply's stage
  direction ("*leans in, smiling*") would have been read aloud -- the system message now says not
  to write them, and the voice drops a `*...*` of a few words (markdown's doubled asterisks are
  kept as before).
- The new tests: `cargo test -p spatiand --bin spatiand figure:: avatar::` (skins, animations
  sampled step, linear and cubic, options, a plain GLB's targets as expressions, sparse accessors,
  the short way round), `cargo test -p spatiand-voice figure`, `cargo test -p spatipal` (the tool
  from what a figure offers, a call changing the look, a wrong choice answered with the right
  ones, the pal's settings over the buddy's and back, a persona's comments left out, a stage
  direction not said), and the one against hemera above.
- Built for Linux and for Android (the room, `spatiand-android`, and SpatiPal); the room's 518
  tests and SpatiPal's 42 pass.

Not checked: in the glasses; on the Deck, the Mac and the Beam Pro (the same code -- the Mac is
built on littleotter only when the owner says so); a VRM with a skeleton (there is still none on
any machine); a figure of separate clothes over one body; a pal's voice (the snapshot room's
SpatiPal was silent).

## What was checked (2026-11-20)

On deepmagpie, overnight, with the owner away (his words: "make sure you use the time to make this
feature polished.. nothing left over, no bug untested"):

- **Against hemera** (`cargo test -p spatipal -- --ignored --test-threads 1 ...`), the small model
  and, where it applies, `Qwen3.8:27b-q3`: `own_pose` 11 of 11 for both (the small model then 16
  runs in a row after a single miss); `make_move` 7 of 7 for both, and what each then says while
  it is made, in character and not claiming it done; `body_is_quick` 16 requests three times
  each, each kept with the quick model or already done by it; `does_the_next` 5 follow-ups three
  times each, each done with a tool; `appearance`.
- **In the snapshot room, SpatiPal typed to**, with a made-up pal on a mannequin: a pose made from
  words and held (44 s, hemera loading first); "forget it" while a move was made (made in 40.7 s,
  not kept, not done); another pose taken while one was made (the late one kept, not taken);
  "Forget that ... a cartwheel instead" (both made at once, the pose not taken, the cartwheel
  done); five turns of windows and poses, a pose asked of `make_move` by a name it had done at
  once; hemera refusing the first ask (a stand-in) -- asked again, and done.
- **A doll from MakeHuman**, as above: each look, each hairstyle given a colour (red, red, blonde),
  a sweater green, a dress blue with black shoes, a two-piece swimsuit white, in the snapshot
  room; its faces in Blender's close-ups (each of the fourteen) and the room's own (talking, a
  held wink, surprise); a made-up pal on it asked "Dye your hair red", "Give me a wink", "Put on
  your swimsuit, and make it white" -- each done by `appearance`. Its figure checked by its
  numbers and dressed only.
- `cargo test -p spatipal` (55), `-p spatiand-voice`, `-p spatiand` (534); clippy; the Beam Pro's
  `cargo ndk check` of `spatiand-android`, SpatiPal and spatiand-voice.

Not checked: in the glasses; a pal's voice saying what it does while a move is made (the
snapshot room's SpatiPal is silent); feet planted in a move hemera makes (its figures slide when
they turn or travel); fingers (not in hemera's motions).

## What was checked: Pixel a pal, and where the figure stands (2026-11-20)

On deepmagpie, in the snapshot room with scratch settings only (no glasses), a made-up pal "Tess"
on the mannequin (`tools/mannequin.py --idle`), private, with a field of its maker's own:

- **The settings window**: Pixel's ("Pal: Pixel (built in)", its lines the settings'); the Pal
  line pressed: Tess chosen and kept in `assistant.json`, Pixel's own lines there untouched; Tess's
  window ("Tess (pals/tess)", her name, "Its own (private)", "figure.glb (its folder's)", her
  described voice); her name changed in the window: written into her `pal.json` with every other
  field as it was and where, `private` still true, the folder `700` and its files `600`.
- **Where the figure stands**: beside SpatiPal's window made 1000 by 700 -- Pixel's robot and
  Tess, on the side away from the pinned windows (the window in the middle of the view), their feet
  at its bottom edge, clear of it (Tess's arms, spread in an A-pose, too: the box she is kept clear
  by is her own width); with SpatiPal's own size the place beside it out of sight, and the robot in
  the corner of the view instead; the window closed (switched on, SpatiPal stays): in the corner;
  a figure of size 2.5 in the corner drawn at about half that (0.20 m, not 0.39), its outer edges
  at the view's; Tess dragged from beside the window's left to its right, a little higher: put
  there (`side = "right"`, `along = 0.125`), kept in `prefs.toml` and there again in a new session;
  a double press: back where she stands by herself, and her place forgotten; with no window, Tess
  dragged to the top right: kept there in the next session, under the status line, while Pixel kept
  its own corner, the bottom left.
- `cargo test -p spatiand` (545: the placement -- beside never over the window on any side at
  any gap, the side away from the middle and the other windows, a moved or resized window followed,
  a window filling the view leaving no room in sight, a figure let go put by the edge it is nearest,
  a corner smaller rather than further in for every corner and a view drawn upside down, a press
  finding the figure, a drag kept and a double press putting it back; where it was put kept as
  words in `prefs.toml`), `cargo test -p spatipal` (64: Pixel first and None gone, an older
  `assistant.json` Pixel's unchanged, a pal edited writing its own files and keeping the rest,
  a personality where the pal keeps it, a pal that cannot be written refused, the choice kept),
  `-p spatiand-voice`; `cargo check --workspace`; the Beam Pro's `cargo ndk check` of
  `spatiand-android` and SpatiPal.

Not checked: in the glasses; on the Deck, the Beam Pro and the Mac themselves (the press and drag
go through the same calls in the Deck's backend and the one the Beam Pro and the Mac share; the
Mac is not built here); a pad's or a mouse's real press on the figure (the snapshot room presses it
through the same calls the backends make, not through a backend's own input); a VRM's figure.

## What was checked: animations from BVH files (2026-11-20)

- `cargo test -p spatiand-voice bvh`: CMU's names and layout, a turn in the file the same turn in
  the motion, a skeleton facing away and one written +Z up brought round, the first frame facing
  the buddy where it stands, 120 frames a second thinned to 30, an SL BVH by its Poser names with
  a reference frame first and no toes, names read for their side and part, what is not a BVH.
  `SPATIAND_BVH_DIR=<folder> cargo test -p spatiand-voice -- --ignored bvh_files` reads every BVH
  in a folder: seven of CMU's (a modern dance, directing traffic and waving, jumping jacks, a walk,
  laughing, balancing on one leg, a stretch) and Max's Bento hand pose, an SL BVH.
- `cargo test -p spatiand --bin spatiand motion::`: a BVH given as the room is told of one,
  played on a made-up figure: its arm raised and lowered as the file's, standing where it stood.
- `cargo test -p spatipal pack::`: BVHs in a pal's `moves/` and `poses/` offered by their names
  with `pal.json`'s words, told to the room by their own files, `idle.bvh` its idle, never let go of
  by its model. `cargo test -p spatiand-voice figure`: Second Life's skeleton by its bones' names,
  among Bento's spine joints and collision volumes.
- In the snapshot room: the CMU motions on the mannequin and on a pal's doll, dressed -- dance
  steps, balancing on one leg with the arms out, a stretch, a stride from the side, jumping jacks.
  SpatiPal with a made-up pal given `Modern Dance.bvh` and `balance.bvh`, typed to: "Do your modern
  dance for me." and "Now balance on one leg." -- each done at once, as its own.
- Not checked: in the glasses; an SL BVH of a whole body (only Max's hand pose was at hand).

## What was checked: smooth edges and hair that swings (2026-12-16)

- The figure drawn with four samples a pixel and its cut-out hair by how much of each pixel it
  covers: the same made-up pal photographed in the snapshot room with the old room and the new,
  side by side -- the outline and the hair stepped before, smooth after.
- `cargo test -p spatiand --bin spatiand sway`: a lock of two bones lags a 40-degree turn of the
  head, keeps its length and settles where it hangs within a second; a picture held still shows
  the animation as it is; flung, it swings no further than it may; a hair mesh is no bone.
- In the snapshot room (`view:` pictures a twelfth of a second apart, a client running): a doll
  with five chains of two bones in a bob, dancing, from behind -- the bob's ends swing out and back
  with her turns, nothing torn. Not checked: in the glasses.

## How a figure is lit (2026-12-16)

The owner, of a pal: "why I feel the model still look ugly... is it cause low poly? Can it be more
realistic?" Drawn small, what a face shows is its light more than its triangles, and every part had
been lit alike: flat colour with a little shade from one light on one side of the room. Now, the
same on every platform:

- Each part is lit as what it is, known by its material's name (`kind_of`: MakeHuman's `skin`,
  `hair`, `eyes`, `brows`, `lashes`, and VRoid's `..._SKIN`, `..._HAIR`, `...EyeIris...`,
  `...FaceEyelash...`): skin with light wrapping past where it turns away, warmer there, and a soft
  sheen; eyes with a bright point of light; hair with a sheen along its strands; cloth with a
  faint one.
- The key light is in front of whoever looks, a little above and to one side, as a portrait is lit
  -- the figure turns to face the buddy -- with light from the sky above and, less, the floor
  below, instead of one grey.
- Its picture is drawn half again finer than the view shows it (at most 1536 pixels square, some
  56 MB with four samples a pixel): as many pixels as the screen gave it had been a little coarser
  than the screen, and blurred the face.

### What was checked

- `cargo test -p spatiand --bin spatiand avatar`: parts are named for their light as above.
- In the snapshot room, two of the owner's pals side by side, before and after each step:
  hair with a sheen, the shirt showing the body under it, faces lit from the front and sharper.
  Not checked then: how much more the Beam Pro's graphics card works for it (next).

## What a figure costs to draw (2026-12-22)

Spati was as good as done before the Beam Pro itself was asked how long it takes to draw: 19 to 22 ms
a frame for both eyes, where Pixel had taken 5.4 to 5.8 and a whole frame is 16.7. A person took
longer still. Now (`crates/spatiand/src/avatar.rs`, the same on every platform):

| A frame of both eyes on the Beam Pro, asleep | before | now |
|---|---|---|
| Spati, 13,700 vertices | 18.6-21.7 ms, 7.3-8.4 of it the processor's | **7.3-8.4 ms**, 1.8-2.3 |
| The kit's sample man, 14,000-30,000 vertices shown | 21.5-24.5 ms, 11.3-14.2 | **14.1-16.7 ms**, 3.2-4.0 |
| Pixel, for comparison | 5.4-5.8 ms, 1.2-1.3 | |

These are for comparing with each other: with the phone asleep its clocks are low.

- **The graphics card moves the vertices** (`MODEL_VERT`), from the joints' matrices, which are sent
  to it each frame in one small picture; of the vertices only a face's are sent, when it changes, and
  only those its targets move. The processor had moved every vertex every frame.
- **Whole surfaces are drawn apart from cut-out ones** (`CUT`: hair, lashes, lace): the card leaves
  out what is behind a surface only where the program may throw nothing away.
- **What is wanted no more is said to be so** (`InvalidateFramebuffer`): the depth and the samples
  of a picture that is done. A phone's card writes them out to memory otherwise.
- **A figure with nothing painted on it is drawn a fifth finer than it is shown**, not half again:
  that was for a painted face. And only as many smaller pictures are made of it as are used; the
  light Spati throws about it is made from one eye's, for both.
- **The depth buffer is spent on the figure alone** (`depth_over`), not on the 100 m of the room:
  its steps had been half a millimetre where the figure floats, which is more than there is between
  a sleeve and an arm when the whole of him is 15 cm tall, and skin came through.

`tools/figure-on-phone.sh OUT [LIST.json [FIGURE.glb...]]` draws a figure on the phone's own graphics
card and says what a frame of it takes, with no glasses, no room and nobody's settings; nothing is
installed. A figure is drawn there as it was before all this: of the sample man's 20,000 pixels some
100 differ, at his edges, but where one thing had come through another. That is right now in his
shoes and his suit's lapel, and less at a sharply bent elbow, where a little skin is still seen: the
sleeve and the arm do cross there.

On the Mac (Apple M6, macOS 27.2, ANGLE over Metal) Spati and the sample man were drawn in the
snapshot room the same day, listening, dancing and talking, and Spati in a blink: as on the Deck and
on Linux, the man compared pixel by pixel. What a frame takes there was not measured.

