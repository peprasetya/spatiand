// A small, flat face of ufbx (third_party/ufbx) for Rust: an FBX file's nodes as they stand at
// rest, which of them its first animations move, and every node's own place, turn and size at any
// moment of an animation. Nothing else of ufbx is reached from Rust.

#include <stdint.h>
#include <string.h>
#include "ufbx.h"

typedef struct spatiand_fbx_node_s {
	const char *name;
	size_t name_len;
	int64_t parent;
	// Its own place, turn (x, y, z, w) and size from its parent, at rest.
	double t[3], r[4], s[3];
	// Whether the animation turns it, and whether it moves it.
	int32_t turned, moved;
	// Its place, turn and size from its parent in the pose its mesh was bound to it in (its
	// skin's bind pose), when the file has one.
	int32_t bound;
	double bt[3], br[4], bs[3];
} spatiand_fbx_node_t;

// The file read from memory: geometry, embedded pictures and external files left out. The scene is
// brought to metres, +Y up (ufbx's own conversion, kept in its root node). `memory` bounds what
// reading it may take. NULL on failure, with why in `error`.
ufbx_scene *spatiand_fbx_load(const void *data, size_t size, size_t memory, char *error, size_t error_size)
{
	ufbx_load_opts opts;
	memset(&opts, 0, sizeof(opts));
	opts.temp_allocator.memory_limit = memory;
	opts.result_allocator.memory_limit = memory;
	opts.ignore_geometry = true;
	opts.ignore_embedded = true;
	opts.load_external_files = false;
	opts.file_format = UFBX_FILE_FORMAT_FBX;
	opts.no_format_from_content = true;
	opts.target_axes = ufbx_axes_right_handed_y_up;
	opts.target_unit_meters = 1.0;
	opts.space_conversion = UFBX_SPACE_CONVERSION_TRANSFORM_ROOT;
	ufbx_error err;
	ufbx_scene *scene = ufbx_load_memory(data, size, &opts, &err);
	if (!scene && error && error_size > 0) {
		ufbx_format_error(error, error_size, &err);
	}
	return scene;
}

void spatiand_fbx_free(ufbx_scene *scene)
{
	ufbx_free_scene(scene);
}

size_t spatiand_fbx_node_count(const ufbx_scene *scene)
{
	return scene->nodes.count;
}

size_t spatiand_fbx_stack_count(const ufbx_scene *scene)
{
	return scene->anim_stacks.count;
}

// An animation's name, its start and end in seconds.
int spatiand_fbx_stack(const ufbx_scene *scene, size_t k, const char **name, size_t *name_len, double *begin, double *end)
{
	if (k >= scene->anim_stacks.count) return 0;
	const ufbx_anim_stack *stack = scene->anim_stacks.data[k];
	*name = stack->name.data;
	*name_len = stack->name.length;
	*begin = stack->time_begin;
	*end = stack->time_end;
	return 1;
}

double spatiand_fbx_fps(const ufbx_scene *scene)
{
	return scene->settings.frames_per_second;
}

static int animates(const ufbx_anim_stack *stack, const ufbx_node *node, const char *prop)
{
	if (!stack) return 0;
	for (size_t l = 0; l < stack->layers.count; l++) {
		if (ufbx_find_anim_prop(stack->layers.data[l], &node->element, prop)) return 1;
	}
	return 0;
}

static void put(const ufbx_transform *x, double t[3], double r[4], double s[3])
{
	t[0] = x->translation.x; t[1] = x->translation.y; t[2] = x->translation.z;
	r[0] = x->rotation.x; r[1] = x->rotation.y; r[2] = x->rotation.z; r[3] = x->rotation.w;
	s[0] = x->scale.x; s[1] = x->scale.y; s[2] = x->scale.z;
}

// Node `i` at rest, and what animation `stack` does to it.
int spatiand_fbx_node(const ufbx_scene *scene, size_t i, size_t stack, spatiand_fbx_node_t *out)
{
	if (i >= scene->nodes.count) return 0;
	const ufbx_node *node = scene->nodes.data[i];
	const ufbx_anim_stack *s = stack < scene->anim_stacks.count ? scene->anim_stacks.data[stack] : NULL;
	out->name = node->name.data;
	out->name_len = node->name.length;
	out->parent = node->parent ? (int64_t)node->parent->typed_id : -1;
	put(&node->local_transform, out->t, out->r, out->s);
	out->turned = animates(s, node, UFBX_Lcl_Rotation);
	out->moved = animates(s, node, UFBX_Lcl_Translation);
	out->bound = 0;
	const ufbx_bone_pose *bp = node->bind_pose ? ufbx_get_bone_pose(node->bind_pose, node) : NULL;
	if (bp) {
		ufbx_transform x = ufbx_matrix_to_transform(&bp->bone_to_parent);
		put(&x, out->bt, out->br, out->bs);
		out->bound = 1;
	}
	return 1;
}

// Every node's own place, turn and size at `time` seconds of animation `stack`: ten numbers a node
// (t x y z, r x y z w, s x y z) into `out`, which has room for `count` nodes.
int spatiand_fbx_evaluate(const ufbx_scene *scene, size_t stack, double time, double *out, size_t count)
{
	if (stack >= scene->anim_stacks.count || count < scene->nodes.count) return 0;
	const ufbx_anim *anim = scene->anim_stacks.data[stack]->anim;
	for (size_t i = 0; i < scene->nodes.count; i++) {
		const ufbx_node *node = scene->nodes.data[i];
		// The root holds the conversion to metres and +Y up, which no animation moves.
		ufbx_transform x = node->is_root ? node->local_transform : ufbx_evaluate_transform(anim, node, time);
		double *o = out + i * 10;
		put(&x, o, o + 3, o + 7);
	}
	return 1;
}
