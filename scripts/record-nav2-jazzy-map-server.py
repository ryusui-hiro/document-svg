#!/usr/bin/env python3
"""Record how Nav2 Jazzy's map_server reads every grey under trinary thresholds.

`docsvg spatial map` and `verify` follow Jazzy's trinary rule as read from its
source (issue #422). This script produces the evidence from the program
itself: it writes a 256 x 1 PGM holding every 8-bit grey and one map YAML per
threshold case, has a running `nav2_map_server` load each YAML through its
`load_map` service, and writes what each pixel became as
tests/fixtures/spatial/nav2-jazzy-map-server.record.txt. A unit test in
src/spatial/nav2.rs holds the crate's reading and written greys to that
record.

    record OUT   Needs ROS 2 Jazzy with nav2_map_server (sourced). Start
                 map_server, load every case, write the record to OUT.
    check A B    Compare two records. Readings must be the same; a different
                 image or package line is only reported.
    probes DIR   Write the PGM and the YAML files only (no ROS needed).

.github/workflows/nav2-map-server.yml runs `record` in a digest-pinned
ros:jazzy-ros-base container and `check`s the result against the committed
record. The record covers map_server's loading only: no Costmap2D, planner or
robot is involved.
"""
import argparse
import os
import pathlib
import subprocess
import sys
import tempfile

RECORD = 'tests/fixtures/spatial/nav2-jazzy-map-server.record.txt'
PACKAGE = 'ros-jazzy-nav2-map-server'
STATES = {0: 'F', 100: 'O', -1: 'U'}

# (occupied_thresh, free_thresh) as written in the YAML. The defaults, the
# two cases of #422, round decimals, the ends, and bands too narrow for an
# unknown grey.
NAMED = [
    ('0.65', '0.196'),
    ('0.65', '0.25'),
    ('0.65', '0.2'),
    ('0.8', '0.2'),
    ('0.65', '0.4'),
    ('0.65', '0.39999999'),
    ('1.0', '0.0'),
    ('1.0', '0.196'),
    ('0.65', '0.0'),
    ('0.2000001', '0.2'),
    ('0.200000001', '0.2'),
    ('0.403', '0.4'),
    (repr(50 / 255), '0.1'),
]


def cases():
    """Every (negate, occupied_thresh, free_thresh), thresholds as YAML text."""
    pairs = list(NAMED)
    # Both thresholds exactly on a grey: free on k/255, occupied on (k+2)/255.
    pairs += [(repr((k + 2) / 255), repr(k / 255)) for k in range(254)]
    return [(negate, occupied, free) for negate in (0, 1) for occupied, free in pairs]


def yaml_name(index):
    return f'case-{index:04}.yaml'


def write_probes(directory):
    directory = pathlib.Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    (directory / 'greys.pgm').write_bytes(b'P5\n256 1\n255\n' + bytes(range(256)))
    for index, (negate, occupied, free) in enumerate(cases()):
        # The keys docsvg writes, in its order.
        (directory / yaml_name(index)).write_text(
            'image: greys.pgm\n'
            'mode: trinary\n'
            'resolution: 0.05\n'
            'origin: [0.0, 0.0, 0.0]\n'
            f'negate: {negate}\n'
            f'occupied_thresh: {occupied}\n'
            f'free_thresh: {free}\n',
            encoding='utf-8')
    return directory


def runs(cells):
    """Pixels 0..255 as runs: F for free, O for occupied, U for unknown."""
    out = []
    for cell in cells:
        state = STATES[cell]
        if out and out[-1][0] == state:
            out[-1][1] += 1
        else:
            out.append([state, 1])
    return ','.join(f'{state}{count}' for state, count in out)


def package_version():
    result = subprocess.run(['dpkg-query', '-W', '-f=${Version}', PACKAGE],
                            capture_output=True, text=True, check=False)
    return result.stdout.strip() if result.returncode == 0 and result.stdout.strip() else 'unknown'


def record(out):
    import rclpy
    from lifecycle_msgs.msg import Transition
    from lifecycle_msgs.srv import ChangeState
    from nav2_msgs.srv import LoadMap

    with tempfile.TemporaryDirectory() as temporary:
        probes = write_probes(temporary)
        server = subprocess.Popen([
            'ros2', 'run', 'nav2_map_server', 'map_server', '--ros-args',
            '-p', f'yaml_filename:={probes / yaml_name(0)}'])
        rclpy.init()
        node = rclpy.create_node('docsvg_map_server_record')
        try:
            def call(client, request, what):
                if not client.wait_for_service(timeout_sec=60.0):
                    raise SystemExit(f'{client.srv_name} did not appear ({what})')
                future = client.call_async(request)
                rclpy.spin_until_future_complete(node, future, timeout_sec=60.0)
                if not future.done() or future.result() is None:
                    raise SystemExit(f'no answer from {client.srv_name} ({what})')
                return future.result()

            change_state = node.create_client(ChangeState, '/map_server/change_state')
            for name, transition in (('configure', Transition.TRANSITION_CONFIGURE),
                                     ('activate', Transition.TRANSITION_ACTIVATE)):
                request = ChangeState.Request()
                request.transition.id = transition
                if not call(change_state, request, name).success:
                    raise SystemExit(f'map_server refused to {name}')

            load_map = node.create_client(LoadMap, '/map_server/load_map')
            lines = []
            for index, (negate, occupied, free) in enumerate(cases()):
                request = LoadMap.Request()
                request.map_url = str(probes / yaml_name(index))
                answer = call(load_map, request, yaml_name(index))
                if answer.result != LoadMap.Response.RESULT_SUCCESS:
                    raise SystemExit(f'load_map result {answer.result} for negate {negate} '
                                     f'occupied_thresh {occupied} free_thresh {free}')
                grid = answer.map
                if (grid.info.width, grid.info.height, len(grid.data)) != (256, 1, 256):
                    raise SystemExit(f'unexpected grid {grid.info.width} x {grid.info.height}')
                lines.append(f'{negate} {occupied} {free} {runs(grid.data)}')
        finally:
            node.destroy_node()
            rclpy.shutdown()
            server.terminate()
            try:
                server.wait(timeout=20)
            except subprocess.TimeoutExpired:
                server.kill()

    header = [
        '# Nav2 Jazzy map_server (nav2_map_server), trinary mode: what its load_map',
        '# service made of a 256 x 1 PGM holding the greys 0..255, per threshold case.',
        '# Written by scripts/record-nav2-jazzy-map-server.py; do not edit by hand.',
        '# Line: negate occupied_thresh free_thresh runs, the runs over pixels 0..255',
        '# (F free = 0, O occupied = 100, U unknown = -1, each with its pixel count).',
        f'# image: {os.environ.get("DOCSVG_NAV2_IMAGE", "unknown")}',
        f'# package: {PACKAGE} {package_version()}',
    ]
    pathlib.Path(out).write_text('\n'.join(header + lines) + '\n', encoding='utf-8')
    print(f'{len(lines)} cases recorded in {out}')


def split(path):
    text = pathlib.Path(path).read_text(encoding='utf-8')
    lines = text.splitlines()
    readings = [line for line in lines if line and not line.startswith('#')]
    pins = [line for line in lines if line.startswith(('# image:', '# package:'))]
    return readings, pins


def check(committed, fresh):
    old_readings, old_pins = split(committed)
    new_readings, new_pins = split(fresh)
    if old_pins != new_pins:
        # Seen as a warning annotation on GitHub; the readings still decide.
        print(f'::warning::this run used {new_pins}, the committed record names {old_pins}')
    if old_readings == new_readings:
        print(f'{len(new_readings)} cases read as in {committed}')
        return 0
    old = {tuple(line.split()[:3]): line for line in old_readings}
    new = {tuple(line.split()[:3]): line for line in new_readings}
    for key in sorted(old.keys() | new.keys()):
        if old.get(key) != new.get(key):
            print(f'committed: {old.get(key)}\nthis run:  {new.get(key)}', file=sys.stderr)
    print(f'map_server read some cases differently from {committed}', file=sys.stderr)
    return 1


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('record').add_argument('out')
    checking = commands.add_parser('check')
    checking.add_argument('committed')
    checking.add_argument('fresh')
    commands.add_parser('probes').add_argument('directory')
    args = parser.parse_args()
    if args.command == 'record':
        record(args.out)
    elif args.command == 'check':
        return check(args.committed, args.fresh)
    else:
        write_probes(args.directory)
    return 0


if __name__ == '__main__':
    sys.exit(main())
