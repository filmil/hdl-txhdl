#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# A phone's video of the four LEDs into pictures and their times, and
# the reader on them (issues 2247 and 2282; ledcam/VIDEO.md).
#
#   bazel run //ledcam:video -- VIDEO WORKDIR
#
# VIDEO is the file as the phone saved it, WORKDIR a directory of its
# own, which must not exist; both may be relative to where bazel was
# run. The reader, //tools/ledcam, and read.sh, which runs it and
# prints what it read, come as the first two arguments from the
# target. It uses the FFmpeg the host has, ffmpeg on PATH; nothing is
# downloaded. It writes WORKDIR/pics, one colour PPM a
# picture, at most 640 pixels either way, with pics/times.txt, each
# picture's time as the video stores it; then WORKDIR/out with the
# reader's bytes; and prints them, each text or each LED's line, as
# read.sh says. The reader's exit code is the script's, and a reader that
# read nothing ends it with an error. WORKDIR may be deleted afterwards.
set -euo pipefail
[ $# -eq 4 ] || { echo "usage: bazel run //ledcam:video -- VIDEO WORKDIR" >&2; exit 2; }
ledcam=$(realpath "$1")
read_sh=$(realpath "$2")
cd "${BUILD_WORKING_DIRECTORY:-.}"
video=$3; work=$4
[ -f "$video" ] || { echo "$video: no such file" >&2; exit 2; }
[ -e "$work" ] && { echo "$work exists; give a new directory" >&2; exit 2; }
mkdir -p "$work/pics"
# 1. Every picture the decoder gives, none added or dropped, in colour,
# since the reader reads a red LED best in red (issue 2283), at
# most 640 pixels either way, each with its time as the video stores it,
# from the same pass: `showinfo` logs each picture's number and time as
# it goes to the file. A phone records at a rate that varies, which is why
# the times are needed; and a phone's video may have an edit list, which
# makes the decoder drop pictures that a separate listing would still
# give, so the times are not taken from another pass.
ffmpeg -hide_banner -nostdin -loglevel info -i "$video" -map 0:v:0 \
  -fps_mode passthrough \
  -vf "showinfo,scale=w='min(640,iw)':h='min(640,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2,format=rgb24" \
  -start_number 1 "$work/pics/%06d.ppm" 2> "$work/ffmpeg.log"
# 2. The times file the reader takes, one "name time" a line: picture n
# of the log is file n + 1.
grep 'Parsed_showinfo' "$work/ffmpeg.log" \
  | sed -n 's/.* n: *\([0-9]*\) .* pts_time:\([-0-9.e]*\).*/\1 \2/p' \
  | awk '{ printf "%06d.ppm %s\n", $1 + 1, $2 }' > "$work/pics/times.txt"
n=$(find "$work/pics" -name '*.ppm' | wc -l)
t=$(wc -l < "$work/pics/times.txt")
echo "pictures $n, times $t"
[ "$n" -gt 0 ] && [ "$n" -eq "$t" ] || { echo "a time for each picture is needed" >&2; exit 1; }
# A picture whose time the video does not hold has an empty field here,
# showinfo's NOPTS; the reader cannot place it, so the video is refused.
while read -r name time; do
  [ -f "$work/pics/$name" ] || { echo "$name has a time and no picture" >&2; exit 1; }
  [ -n "$time" ] || { echo "$name has no time in the video; record again, or say which phone" >&2; exit 1; }
done < "$work/pics/times.txt"
# 3. The reader, and what it read.
exec bash "$read_sh" "$ledcam" "$work/pics" "$work/out" "$work/pics/times.txt"
