# The pal builder kit: make a pal of your own

A **pal** is a folder you make, outside Spatiand's source, which SpatiPal becomes when it is chosen: a
name, a personality, a 3D figure that changes clothes and moves, a voice (`docs/spatipal-pals.md` is the
format, and what SpatiPal and the room do with a pal). **Spati**, a small being made of cubes of
light, is built in and is always there; every other pal is optional and made by whoever wants one. This kit is for making one.

The kit is one Blender script, `tools/pal-kit/build.py`, and a made-up sample pal, `tools/pal-kit/sample/`.
The script builds a **MakeHuman** person -- body, skin, eyes, brows, hair, clothes, face expressions, hair
that swings, 32 animations -- and writes the glTF figure the room reads. What you do with it is up to
you: nothing of any pal is kept in this repository, and the sample is an invented man.

You can also bring your own figure instead (a human avatar from anywhere): see "Your own avatar" below.

## What the kit makes

- **A body** from MakeHuman's macros (gender, age, muscle, weight, height, the ethnic mix) and any targets,
  with a skin and MakeHuman's game-engine skeleton (53 bones). Made lighter to the size you ask for.
- **Eyes, eyebrows, eyelashes, hair, clothes** from MPFB's own library (or any MakeHuman asset you add to
  it), each worn as a **layer** over the whole body, fitted to it and weighted from the skin under it, so
  that it moves with the body and nothing of the body is hidden or cut away. Hair and clothes are the
  figure's **options** (`hair=short`, `outfit=casual`), which SpatiPal's model chooses between.
- **Colours that change**: hair and each garment are made so that a colour asked for ("make it red")
  takes the place of the material's own.
- **Faces**: MakeHuman's own expression units, mixed into shape keys (`blink`, `aa`, `oh`, `happy`,
  `relaxed`, `surprised` are the room's; `smile`, `grin`, `wink`, `pout`, `kiss`, `angry`, `sad`,
  `eyebrow_raise` can be held).
- **Hair that swings**: chains of bones through the hair, which the room swings as springs.
- **32 animations** (`idle`, `listening`, `attentive`, `hearing`, `thinking`, `pondering`, `working`,
  `talking`, `happy` -- the states the room plays by itself -- and `wave`, `shrug`, `laugh`, `clap`,
  `point`, `beckon`, `jump`, `stretch`, `facepalm`, `eye_roll`, `stomp`, `spin`, `dance`, `blow_kiss`,
  `hair_flip`, `curtsy`, `hand_on_hip`, `hands_on_hips`, `arms_crossed`, `pout`, `shy`, `lean_in`,
  `glamour`). Hands are put where they go on the body by an arm solver (the wrist at a point, the
  elbow towards a hint), not by turning joints one by one, which crossed arms open and left hands
  inside the body.
- **Clothes made on another body**, brought onto this one (below).
- **The glTF**: binary, joints and animations as Blender's NLA tracks, morph targets without normals,
  pictures as small JPEG and PNG, every face off by default.

## What you need

- **Blender 5.3** (`blender` on the path; the script runs in the background, no window).
- **MPFB 2**, MakeHuman's Blender extension, enabled: in Blender, Edit, Preferences, Get Extensions,
  search for MPFB. Then, in its panel, download its **asset packs** (the system assets: skins, hair,
  clothes, eyes, brows, lashes), which is what the sample uses. Assets you add to MPFB's user data (a
  clothes folder with a `.mhclo`, `.mhmat` and `.obj`) are found by name too.
- Python's numpy, which Blender ships with.

The script finds MPFB's services in the running Blender; it stops with "MPFB is not installed" if they are
not there.

## Build the sample

```text
mkdir -p work && cd work
blender -b --python /path/to/spatiand/tools/pal-kit/build.py -- /path/to/spatiand/tools/pal-kit/sample/settings.json
```

It takes about fifteen seconds and writes `figure.glb` (about 5.7 MB: the body, two hairstyles, three
outfits of one to three garments, 32 animations and 14 faces) in the folder you ran it in; **everything
the kit writes goes relative to that folder**, so run it in a work folder, not in the repository. The
log says what it made (`pal-kit: ...`). MPFB's "Tried to locate non-existing asset" warnings are its own
first look-up and are harmless.

## Make a pal and install it

1. Copy the sample folder, or make your own: `pal.json`, `persona.md`, and the `figure.glb` the kit
   wrote.

   ```text
   mkdir ~/.config/spatiand/apps/assistant/pals/arlo
   cp tools/pal-kit/sample/pal.json tools/pal-kit/sample/persona.md ~/.config/spatiand/apps/assistant/pals/arlo/
   cp work/figure.glb ~/.config/spatiand/apps/assistant/pals/arlo/
   chmod 700 ~/.config/spatiand/apps/assistant/pals/arlo
   chmod 600 ~/.config/spatiand/apps/assistant/pals/arlo/*
   ```

2. In SpatiPal's Settings, **Pal** steps through Spati and then each pal installed: choose yours. A
   pal's files are read again within ten seconds, so editing `persona.md` or `pal.json` needs no restart.
   The folder is shared by spatiand-sync with your other machines, so the pal appears on all of them
   (a file over 64 MiB is not sent: `texture` below keeps a figure small).
3. `pal.json` says, in words for the pal's model, what the figure offers: its outfits and hairstyles
   under `options` (the group `outfit` and the option name are the node names `outfit=casual`, the
   words are what the model reads), its `moves` and `poses`, its `faces`, its `colours`, which of
   its moves are `loops`. The sample's `pal.json` has every one. `docs/spatipal-pals.md` explains each
   field and what the room does with them.

The name that comes after `=` in the settings (`outfit`: `casual`, `smart`, `summer`; `hair`: `short`,
`swept`) is the name in `pal.json`'s `options`. A material named in `colour_names` (below) is the name
in `pal.json`'s `colours`.

## Settings

The settings are a JSON file (which has no comments, so the sample has none: this is the key to it).
Every key is optional except where it says; a feature is off until its key is there. Lengths are in
metres, on the figure at its own size.

### The body

| Key | |
|---|---|
| `out` | The glTF to write. Default `figure.glb`. Folders are made. |
| `save_blend` | A file name (next to `out`) to save the Blender scene to, to look at or work on in Blender. Default: not saved. |
| `macros` | MakeHuman's macro sliders: `gender` (0 woman, 1 man), `age`, `muscle`, `weight`, `height`, `proportions`, and the mix `caucasian`, `asian`, `african` (the mix also decides how the faces are blended). Each 0 to 1; 0.5 is the middle. |
| `targets` | `{"<path under MPFB's targets>": weight}`: any MakeHuman target at a weight, for the shapes the macros do not give. |
| `skin` | An MPFB skin by name (`young_caucasian_male`). |
| `eyes`, `eyebrows`, `eyelashes` | MPFB assets: `low-poly`, `eyebrow001`, `eyelashes01` are the defaults. |
| `teeth` | An MPFB teeth asset (`teeth_base`). None by default. |
| `eye_tint` | `{"hue": 0.08, "saturation": 0.55, "value": 0.85}`: the irises' colour (hue 0 to 1 round the colour wheel). Only the coloured part of the eye's picture changes; the whites stay. |
| `brow_tint` | `[r, g, b]` (0 to 1): the eyebrows' colour. |
| `body_ratio` | How much of the body's faces to keep, 0.1 to 1. Default 0.5. The body is made lighter after the faces are measured on the whole one. |
| `keep_face` | `{"below": 0.03, "factor": 1.0}`: keeps the head and face finer when the body is made lighter -- from `below` metres below the head bone's root up. |
| `texture` | `{"skin": 2048, "cut": 512, "other": 1024}`: the largest picture, in pixels, for the skin, for hair, brows and lashes (those keep their transparency, as PNG), and for everything else (JPEG). Defaults 1024, 256, 512. |
| `jpeg_quality` | Default 82. |
| `frame_step` | Every this many frames of the 30 a second are kept in the animations. Default 3. |

### Faces and the mouth

| Key | |
|---|---|
| `faces` | `{"name": {"unit": amount}}`: each face is a mix of MakeHuman's expression units (`eye-left-closure`, `mouth-open`, `mouth-corner-puller`, `eyebrows-left-up`, `mouth-pursing`... the names of the files under MPFB's `targets/expression/units/<race>/`). The default is the 14 faces above, which you rarely need to change: give this key only to add or redefine faces. `blink`, `aa`, `oh`, `happy`, `relaxed`, `surprised` are the names the room uses. |
| `soften_mouth` | `{"keys": ["happy", "smile"], "factor": 0.5, "radius": 0.04}`: in the faces named, the movement round the lips is cut to `factor` (fading out by `radius` from the middle of the lips). For a smile that, with the mouth open while the figure talks, would bring the inside of the mouth out through the lip corners. |
| `mouth_material` | `{"colour": [0.10, 0.03, 0.03]}`: the inside of the mouth made a dark material of its own (and dark in the skin picture), where the skin picture has a flat red. For a figure with no teeth or tongue; `behind` and `bleed` fine-tune where. |
| `makeup` | Painted on the skin picture. `{"lips": {"colour": [0.86, 0.42, 0.47], "strength": 0.6}, "blush": {"colour": [0.95, 0.6, 0.62], "strength": 0.25, "radius": 0.022}, "concealer": {"strength": 0.7}, "mouth_inside": {"colour": [0.16, 0.05, 0.05]}}`: lips tinted, cheeks blushed, the rims under the eyes brightened to the skin there, the inside of the mouth shadowed. Each its own sub-key; the numbers shown are the defaults of what is not given. |
| `lighten_scalp` | `{"sides": ["left"], "strength": 0.85}`: the skin picture's dark scalp shading at the temples drawn towards the skin colour, for a hair that is tucked behind an ear and would show it as shaven (`az` and `z` bound the area, `feather`, `range`, `skin_percentile` shape it). |

### Hair

`hair` is `{"<look>": spec}` -- each look is an option of the figure's `hair` group. A spec is either an
MPFB hair's name, or `{"asset": "short02", ...}` with any of the following, applied in this order; a look of
several hairs worn together is a list of specs.

| Key of a spec | |
|---|---|
| `asset` | An MPFB hair. Required. |
| `keep`, `end`, `tuck`, `front` | Hair cut shorter (`trim`; it is done when `end` or `tuck` is given): what hangs below `keep` (default 0.07, above the head bone's root) is squeezed so that it ends at `end` (negative: below the head's root), and pulled in towards the head by up to `tuck` (0 to 1); hair within `front` degrees of the face is left. Written flat in the spec (`"end": -0.12`). |
| `fringe_line`, `fringe_squash`, `curl`, `volume`, `length` | `shape_bob`. `fringe_line`: `{"points": [[x, height], ...], "front": 0.06, "keep": 0.12, "out": 1.03}` lifts the fringe clear of the eyes along a line (x from the middle between the ears, height from the middle between the ears too). `fringe_squash`: `{"front", "h", "x_full", "keep"}` draws the fringe up towards the hairline, most in the middle. `curl`: `{"start": 0.035, "up": 0.01, "in": 0.12}` curls the ends under. `volume`: crown volume (0.06 is some). `length`: `{"from": -0.02, "to": -0.22, "flare": 0.0, "front": 0.07}` stretches the hair down so that its ends come to `to` (from the middle between the ears) and spreads them a little (`flare`). |
| `curtain` | `{"width": 45, "cut": 0.35, "sweep": 28, "extend": 0.02, "out": 0.05}`: the fringe (the lock lying in front, above the ears) parted in the middle and swept to either side, shorter in the middle. |
| `tuck_ears` | `{"front": 75, "behind": 18, "reach": 40, "above": 0.035, "rise": 0.06, "in": 0.06, "hug": 0.05, "sides": ["left"], "subdivide": 1, "lie": 0.01}`: hair at the sides slipped behind an ear (or both: `sides`; the default is both ears if the key is left out). `subdivide` makes a low-poly hair finer round the ear first, so that it folds at the ear's top; `lie` lays it flat on the head. |
| `fringe_cut` | `{"z": 0.06, "front": 0.055, "x": 0.065}`: the hair's own fringe taken away below a hairline in front, for `airy` strands instead. |
| `length` (drape) | Whenever `length` is given the hair is also **draped** over the body: what hangs below `length.below` (default -0.04, from the middle between the ears) is pushed out of the neck, shoulders and back to `length.gap` (default 0.012) off the skin and evened, so that it falls in one sheet. |
| `fringe`, `fringe_low`, `fringe_high` | Only the fringe of this hair is kept: its faces within `fringe` degrees of the front (and, from the middle between the ears, between `fringe_low` and `fringe_high` metres high; defaults -0.02 and 1.0), for a fringe worn with another hair in the same look. |
| `airy` | A see-through fringe of separate strands, an object of its own: `{"seed": 7, "segments": 8, "locks": [[u0, u1, v0, v1]], "layers": [{"count": 18, "span": 42, "root": 0.095, "tip": 0.025, "tip_side": 0.01, "width": [0.004, 0.009], "jitter": 0.005, "off": 0.004, "over": 0.0025, "fan": 3, "clump": 0.5}]}`: strands of varied width from the front of the hair down to the brows, gathered in twos and threes at the tips, with gaps for the forehead to show; `locks` give the part of the hair's picture a strand takes its shape from. |

Other hair keys of the settings:

| Key | |
|---|---|
| `hair_colour` | `[r, g, b]` (0 to 1): the hair's own colour, whatever its picture was. A colour asked for in the room replaces it. |
| `hair_alpha` | `{"lo": 0.2, "hi": 0.5, "flat": 0.55, "blur": 1, "solid": true}`: the hair's transparency made `solid` inside (soft only at its edges) and its picture's light and dark made gentler and a little soft (`flat`, `blur`), because the fine specks of a hair picture, drawn small in the room, look like frizz. Without `solid` the edge is only smoothed between `lo` and `hi`. |
| `hair_swing` | `false` leaves the swinging bones out. Default true. |
| `hair_chains` | A subset of `["l", "bl", "b", "br", "r"]`: the chains of two bones to make (left, back-left, back, back-right, right). Default all five; a ponytail wants `["b"]`. |
| `face_hair` | The look whose hair the chains are made from, and which the face pictures show. Default: the first look. |

### Clothes

`outfits` is `{"<look>": [garment, ...]}` -- each look is an option of the figure's `outfit` group. A
garment is an MPFB clothes asset's name, or `{"asset": ..., ...}` with:

| Key | |
|---|---|
| `asset` | An MPFB clothes asset. Required. |
| `tint` | `[r, g, b]` (0 to 1): its picture multiplied by it. |
| `ratio` | How much of its faces to keep (shoes and lace come with far more than a small figure needs). |
| `cut` | `true`: its see-through parts are kept (lace, frills, fishnet). |
| `skirt` | `true`: a long skirt, hung from the hips: below them it follows the pelvis and, the lower it is, the thighs, never the calves. |
| `crop` | `{"bone": "spine_02", "above": 0.0}`: cut off below the head of that bone plus `above`, with a straight hem (a T-shirt made a crop top). |

An outfit of `[]` is an empty option (the figure with no clothes, to be chosen only when asked).

| Key | |
|---|---|
| `stand_off` | How far each garment is first pushed out along its surface, so that the skin does not show through where it was fitted close. Default 0.004. |
| `stand_off_by` | `{"<asset>": metres}`: a garment that needs more (or less). |
| `layer_ratio`, `layer_ratio_all` | How much of the layers' faces to keep: by layer name (`{"hair=short": 0.7}`), or for all. Default all. |
| `colour_names` | `{"<asset>": "suit"}`: the material name of a garment, which is the name `pal.json`'s `colours` uses, so that its colour can be changed by words. Hair is always `hair`. A garment of several colours (a pattern, a stripe) is kept as it is, not made one colour. |

### Clothes made on another body

Clothes that were made for another body -- a reference body and its skeleton in a .blend of its own, as
the open avatars with Second Life's skeleton are -- can be worn by this one.

1. Have a .blend with the **reference body** (a mesh object, say `Reference`, with an Armature modifier)
   and the **garments** (mesh objects, each weighted to the same skeleton by vertex groups of the
   skeleton's bones, with its pictures packed in the file or beside it).
2. Add the outfit to `sl_outfits`:

   ```json
   "sl_outfits": {
     "borrowed": {
       "blend": "~/clothes/jacket.blend",
       "objects": ["Jacket", "Trousers"],
       "body": "Reference",
       "ratio": 0.8,
       "ratios": {"Jacket": 0.6},
       "tighten": {"objects": ["Jacket"], "k": 0.6},
       "textures": ["~/clothes/textures"],
       "drop_materials": ["extra"],
       "pictures": {"cloth": {"colour": "pictures/cloth.png", "rough": 0.8}},
       "shapes_body": true
     }
   }
   ```

   `borrowed` is the look's name (an option of the `outfit` group).

| Key | |
|---|---|
| `blend`, `objects`, `body` | The file, the garments' names in it, and the reference body's name (default `Reference`). The reference body's skeleton is found from its Armature modifier. Required: `blend` and `objects`. |
| `ratio`, `ratios` | How much of the faces to keep, for all or by object name. |
| `textures` | Folders to look in for a picture the file refers to and cannot find where it was saved. |
| `pictures` | `{"<material>": {"colour": file, "normal": file, "metal": 0, "rough": 0.7}}`: pictures for a material that has none in the file (paths relative to the .blend). |
| `drop_materials` | Materials whose faces are left out, for a piece made with several to choose from, one shown at a time. |
| `tighten` | `{"objects": [...], "gap": 0.006, "k": 0.5, "k_low": 1.0, "reach": 0.2, "smooth": 6}`: the garments drawn in towards the skin: the distance out past `gap` is cut to `k` above the hips (a number, or `{"<object>": k}`), easing to `k_low` at the knees; the moves smoothed over the cloth. For a garment made for a fuller figure. |
| `shapes_body` | Default true: the body is shaped to sit just inside these garments where they are close-fitting (`fit` below). `false` for a loose garment that would press dents into the body for every outfit, since the body is one. |

How the garments are carried: from the reference body's proportions to this one's, **band by band up
the body**. The two bodies' crotch, hip, waist, chest, shoulder and neck heights are measured and a
height is carried between them by a smooth curve through those **marks**, and the width, front and back
at each height are scaled by the ratio of the two bodies' sections; from the chest up the width goes to the
ratio of the two shoulder joints, which is the same however each body holds its arms. What hangs on the
lower legs (the group names of the knee, ankle and foot) is carried by the legs instead, the shin's length
and the calf's girth taken as this body's. The garments keep their own weights: the reference skeleton's
groups (`mPelvis`, `mTorso`, `mChest`, `mNeck`, `mShoulderLeft`, `mHipLeft`, `mKneeLeft`, and the collision
volumes `BELLY`, `L_UPPER_ARM`...) are read as the bones of this skeleton (`SL_TO_MH` in the script says
which), and anything given no weight hangs from the pelvis.

| Key | |
|---|---|
| `warp` | `{"marks": ["crotch", "hip", "waist", "shoulder", "neck"], "smooth_heights": true, "smooth": 4, "hold_above": "neck"}`. `marks`: fewer is straighter -- a garment's straight edges stay straight only with few marks and the height between carried smoothly (add `underbust` and `bust` for a garment that follows the chest). `smooth`: how many heights the ratios are averaged over. `hold_above`: from this mark up, the width ratio is held where it is. |
| `fit` | `{"gap": 0.004, "reach": 0.03, "most_out": 0.015, "most_in": 0.04, "garment_gap": 0.003, "garment_reach": 0.08}`: the body shaped to sit `gap` inside the garments, with the garment within `reach` along each vertex's normal, no further out than `most_out` nor in than `most_in`, the movement smoothed; and each garment's own vertices put at least `garment_gap` outside the skin, within `garment_reach`. |

Clothes taken from MPFB's library need none of this: each is made for the body and weighted from the skin.

### Pictures to look at

| Key | |
|---|---|
| `preview` | A folder (relative to where you run it): small pictures of each look, of each face, of the eyes blinking, and (with `lighten_scalp`) of the scalp work. |
| `preview_shots` | `[["<file>", "<outfit>", "<hair>", "<animation>", <seconds>, <side>]]`: the full-length pictures, one each: that outfit and hair, standing at that moment of that animation, seen from the front, or (`true`) the side. |
| `face_outfit` | The outfit the face pictures show. Default: the first. |

The preview is a flat picture (Blender's workbench): a changeable colour is its grey picture there, so
hair and clothes look pale; they are coloured in the room.

## Moves and poses of your own

The 32 animations are in the figure. More come from **BVH files** (motion capture: CMU's free
2,548 motions, Mixamo's, packs you have a licence for, your own) put in the pal's folder, with no
change to the figure:

```text
arlo/
  moves/happy_dance.bvh        played once, as a move
  poses/leaning.bvh            held, looping, as a pose
  moves/idle.bvh               its idle
```

The name is the file's, in small letters with `_` for spaces (`Happy Dance.bvh` is `happy_dance`). Give
each words in `pal.json` (`"moves": {"happy_dance": "a little happy dance"}`), else it is offered as
"a move you were given". **`loops`** names the moves that are kept up until something else is chosen
(`"loops": ["happy_dance", "salsa"]`: dances); the rest are done once. The room finds the BVH's joints by
their names (CMU, Mixamo, Second Life, Unreal, 3ds Max biped, Rigify) or by their shape, and carries the
motion onto the figure; it is the same on every platform. Check a BVH's licence before putting it in a pal
you share.

SpatiPal's model can also pose any figure with a body **in words** (arms folded, hands on hips, thinking,
a shrug...), and make new moves from words, with no animation file at all: `docs/spatipal-pals.md`,
"Poses of its own" and "Moves and poses made from words".

## Your own avatar

The kit is one way to a figure, not the only one. **Any rigged human `.glb` or `.vrm` works as a pal's
figure**: put it in the pal's folder, name it in `pal.json` (`"figure": "avatar.glb"`), and install the
pal as above. When someone puts a human avatar there, it should just work:

- It is shown beside SpatiPal's window or in a corner, facing the buddy (`size` in `pal.json` scales it).
- **With no animations of its own** (an avatar as it was made has no idle), the room stands it at ease --
  arms down by its sides, a little forward -- instead of in the pose it was bound in, with arms held
  out. A pose asked for, a move, or an animation of its own takes over as usual.
- **SpatiPal's word poses work on it**, whatever its joints are called: the room finds a person's arms,
  legs, spine and head by their names (a VRM's humanoid, Second Life's, Mixamo's...) or by their shape at
  rest.
- BVH files work as above.
- Its **options** are nodes named `group=option` (`outfit=dress`, `hair=long`), its **colours** are its
  materials' names, its **face** is its VRM expressions or its morph targets by name (`blink`, `aa`, `oh`,
  `happy`...), its **swinging hair** is bones named `hair...` (or a VRM's secondary bones).
  `docs/spatipal-pals.md` ("The figure") says it all; nothing is needed that the avatar does not have.

A VRM's licence is in its meta; many forbid some uses or use by anyone but their author.

## The script, in brief

`tools/pal-kit/build.py` is one file, a function for each thing it does, so that you can read what a key
does and change it. In order:

1. The body, eyes, brows, lashes, teeth; then every hair and every outfit, each an object named
   `hair=<look>`, `outfit=<look>` (several garments of one look are `outfit=<look>.001`, `.002`, which the
   room reads as the same option) with MPFB's masks taken off, so that nothing is hidden.
2. The whole body's expression units are measured; the skin picture is painted (`lighten_scalp`,
   `makeup`); the body and the layers are made lighter.
3. Clothes from another body are carried over and the body shaped to them; every garment takes its
   weights again from the skin under it and is put clear of it.
4. Faces become shape keys; the mouth is softened and made dark inside.
5. Materials are simplified (a picture of the colour, no larger than needed), hair made solid, colours
   made changeable.
6. Hair bones are added and weighted; the animations are made (`clips`) and each becomes an NLA
   track of its name.
7. The glTF is written.

To change an animation, edit `clips`: a pose is `{bone: [(control, degrees), ...]}`, where a control is
`fwd`, `back`, `up`, `down`, `left`, `right`, `out`, `in`, `twist` or `turn`, `lift` / `shift` /
`ahead` for the hips (metres), and a hand's place on the body is `reach.L` / `reach.R`. The notes above the
`BONE_OF` table say it in full. To remove an animation, take it out of the table; `idle` and the room's
state names are the ones it plays by itself.
