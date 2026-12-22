# Robot recordings on the floor plan

`docsvg robotlog` reads a ROS 2 recording (MCAP) without ROS: the robot's camera as a video for a model that asks for intervals, with where the robot was in every frame, and the model's findings as annotations on the floor plan.

After an inspection round, a model can look through the camera's recording and say when it saw something. Where that was is in the recording too, in the robot's localisation. docsvg joins the two: the model gives a time, and the log's poses and the [calibrated floor plan](spatial.md) give the place. A model is never asked for coordinates. The recording is only read; nothing is sent anywhere, no ROS node runs and no robot is commanded.

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- A recording in MCAP, as `ros2 bag record -s mcap` writes it. A SQLite recording (`.db3`) is converted first with `ros2 bag convert`; a file compressed as a whole (`.mcap.zstd`) is unpacked first.
- To place findings: the folder `docsvg spatial map` wrote for the floor and the drawing it was made from, and a recording localised in that same map.

## Read a recording {#quick}

```bash
docsvg robotlog topics run.mcap
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose --metadata
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 1.5 --end 5 --fps 1 --output reads/1
```

`topics` lists what the recording holds and what each topic can be read as. `--metadata` gives the video's length, size and rate, how many frames have a position, and the `video_id` to give the model. The last command writes the frames of [1.5, 5) s, one a second:

```text
frame 1 at 1.400 s (-0.100 s from 1.500 s): at (2.472, -0.418) m, 30.0° in map
frame 2 at 2.400 s (-0.100 s from 2.500 s): at (2.905, -0.168) m, 30.0° in map
frame 3 at 4.600 s (+0.100 s from 4.500 s): at (3.858, 0.382) m, 30.0° in map, interpolated
no frame for 3.500 s: no frame was recorded within 0.5 s; the nearest is at 2.8 s
3 frame(s) into reads/1
```

`reads/1` holds a PNG per frame and `read.json`. The exit status is 1 when a second has no frame. The same request can come as JSON, as a `video_read_call` carries it: `--request request.json`, with the fields of [Show a model SVG motion as video](video-read.md#read).

## What is read {#types}

| Message type | Used as |
|---|---|
| `sensor_msgs/msg/CompressedImage` (JPEG, PNG) | `--camera` |
| `sensor_msgs/msg/Image` (`rgb8`, `bgr8`, `mono8`) | `--camera` |
| `geometry_msgs/msg/PoseWithCovarianceStamped` | `--pose` |
| `tf2_msgs/msg/TFMessage` | `--pose /tf`; `/tf_static` is always read |
| `sensor_msgs/msg/LaserScan` | `--laser`, for findings |

Any other type, a picture in another encoding (depth pictures among them), a topic whose message definition is not in the file and any encoding but CDR are refused with the reason. Chunks may be uncompressed, LZ4 or Zstandard, and their checksums are checked. A recording cut short by a power loss is read up to its last whole record, with a note.

## Frames are never made up {#frames}

- **The nearest recorded frame.** Seconds count from the camera's first message. Each second asked for gets the message nearest to it, and `offset_seconds` always says how far that is. One further away than `--max-frame-offset` (0.5 s) is listed in `missing` with the reason. When no second has a frame, the read is refused.
- **Once each.** Asking for more frames a second than the camera recorded returns every frame once, with a note.
- **Whole pixels.** `--crop` is in the camera's pixels and is widened to whole ones. `--size` fits the picture inside without stretching it. The limits are those of [`docsvg motion read`](video-read.md#limits).

## Time and position {#time}

- **Which clock.** A message has the stamp of the sensor and the time the recorder wrote it down. Stamps are used when every topic read has them and they stay within 2 s of the recorder's clock; otherwise the recorder's clock is used for all topics, with a note. `--metadata` shows the difference per topic, and `--time stamp` or `--time log` decides it yourself. The choice is part of `video_id`.
- **Position.** Between two samples at most `--max-pose-gap` (1 s) apart the position is interpolated and marked `interpolated`. Otherwise the nearest sample is taken if it is at most half that far away, and if not the frame has no pose and `pose_missing` says why.
- **Covariance** is that of the nearest sample: xx, xy and yy in m², yaw in rad². It is `null` when the recording gives none, as with `/tf`.
- **Transforms.** With `--pose /tf` the position is the chain from `--map-frame` (`map`) to `--base-frame` (`base_link`).

## Findings on the floor plan {#findings}

Ask the model for findings in the shape `docsvg robotlog schema` prints (`schemas/robotlog-findings-1.0.schema.json`, for structured outputs in strict mode). It names the frame that shows the finding best, not a place:

```json
{"schema": "document-svg/robotlog-findings", "schema_version": "1.0",
 "video_id": "docsvg-robot-cfb903584386f2703c6684bf", "revision": "cfb9…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "findings": [{"id": "pallet", "start_seconds": 2.2, "end_seconds": 2.8, "frame_seconds": 2.4,
   "text": "A pallet stands in the aisle.", "label": "obstacle", "image_x": null, "confidence": null}]}
```

```bash
docsvg robotlog findings run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --findings findings.json --read reads/1 --map maps/floor1 --drawing floor.svg --output notes.json
```

```text
placed pallet at map point [2.905256,-0.167949] (from the robot)
1 placed, 0 not. Every annotation needs a person's review.
```

`notes.json` is a sidecar of [annotations](annotations.md) on the drawing: a point, `origin.type` `ai`, review `needs_review`, the recording's and the frame's SHA-256 as evidence, and in `body.value` the map point, the robot's pose and covariance, and the regions of the floor plan there.

The place is **where the robot was**, not what it looked at. With a laser and the camera's horizontal field of view, a finding that says how far across the frame it is (`image_x`, 0 to 1) goes to what the laser met in that direction:

```bash
docsvg robotlog findings run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --laser /scan --camera-fov 70 --findings findings.json --read reads/1 \
  --map maps/floor1 --drawing floor.svg --output notes.json
```

Where the camera is on the robot comes from the recording's transforms, or from `--camera-mount X,Y,YAW` (metres and degrees). `place_from` says `laser` or `robot`, and `place` why the laser was not used.

A finding is never dropped in silence. One that cannot be placed is listed with its words and a reason, and the exit status is 1:

| Reason | Meaning |
|---|---|
| `invalid`, `duplicate_id` | No text or id, a reversed time, or an id used twice |
| `outside_recording` | It ends after the recording does |
| `not_shown` | No frame at `frame_seconds` was returned, or it is outside the finding's time |
| `no_pose` | The recording does not say where the robot was |
| `outside_drawing` | The place is not on the drawing |

Findings about another recording or revision, a map made from another drawing and poses in another frame than the map's are refused as a whole.

## From Rust {#api}

```rust
use document_svg::motion::video::{ReadRequest, VideoLimits};
use document_svg::robotlog::{Options, RobotLog};

let options = Options { pose: Some("/amcl_pose".into()), ..Options::new("/camera/image_raw/compressed") };
let mut log = RobotLog::open("run.mcap".as_ref(), &options)?;
let (request, _ignored) = ReadRequest::from_value(&serde_json::json!({
    "start_seconds": 1.5, "end_seconds": 5.0, "frames": {"fps": 1}
}))?;
let read = log.read(&request, &VideoLimits::default())?;
```

`annotate_findings` does what `docsvg robotlog findings` does, and `topics` lists a recording. There is no MCP tool for this yet.

## What is not verified {#unverified}

This was checked with small synthetic recordings, some of them written by the MCAP project's own library, and without a robot, ROS, an API key or a network:

- Recordings of real robots, and very large ones.
- Whether the camera's clock and the localisation's clock agree on your robot. `--metadata` only compares each with the recorder's.
- How a provider's server-side `video_read` handles a video of this kind.
- How well a model's `image_x` matches what it saw. Lens distortion is not corrected.

## Pitfalls {#pitfalls}

> [!WARNING]
> **The point is as good as the localisation.** A robot that is lost records confident wrong poses. Look at the covariance and at the frames around a finding before you act on it.

> [!WARNING]
> **The recorder's clock hides delays.** When stamps are not used, a picture that took 300 ms to arrive is matched with a position 300 ms later. At 1 m/s that is 30 cm.

> [!WARNING]
> **A laser sees one height.** It meets what stands at the scanner's height in that direction, which may be a wall behind a pallet or a table's leg in front of it.

> [!WARNING]
> **Recordings show people and places.** docsvg sends nothing, but the frames in `reads/` leave your computer when your app puts them in a request to a model.

## Related pages {#related}

- [Failure hypotheses](failure-hypotheses.md): why a recorded run failed, tried in simulation.
- [Map updates from a robot's round](map-updates.md): differences the laser confirms, and a proposal for a new map.
- [Floor plans to robot maps](spatial.md): the calibration and the map findings are placed with.
- [Show a model SVG motion as video](video-read.md): the same read request, answered from an SVG.
- [Annotations](annotations.md): the annotation contract and review.
- [Command line](cli.md): every `docsvg` command.
