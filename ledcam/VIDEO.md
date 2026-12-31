# A video of the four LEDs

The board's design, `//ledcam:ledcam_pnr`, sends a short text on each of
the four user LEDs of the AX7A200B, over and over: `L0 00`, `L0 01` and on
for LED 0, the LED by L13 (led1 on the board), `L1 00` for LED 1 by M13
(led2), `L2 ..` for LED 2 by K14 (led3), and `L3 ..` for LED 3 by K13
(led4). A text takes about 4.4 s to send. The count in it goes up by one
with each text, so a text that is missing shows up.

## What the LEDs look like

From the moment the design starts, all four flicker quickly and unevenly,
each in its own pattern, up to fifteen changes a second. About every 20
seconds (300 symbols, then until every LED has finished its text),
starting at once when the design is loaded, all four light
together for two thirds of a second, go dark together for two thirds of
a second, and then light one at a time, LED 0 to LED 3, a short flash
each. A board whose four LEDs stay dark, stay lit, or blink together all
the time is not running this design.

## Recording

1. Set the phone to video at 30 frames a second, at normal speed: not
   slow motion, time lapse, cinematic or night mode. 60 a second works
   too, but makes twice the pictures. Turn off an automatic or low-light
   frame rate if the phone has one, and HDR video or 10-bit colour if
   it has them: the reader has been tried only on the plain mode.
2. Hold the phone sideways, the picture wider than it is tall, and stand
   it on something firm that does not move, 20 to 30 cm from the board,
   so that all four LEDs are in the picture and take up at least a third
   of its width. Do not zoom. Ordinary room light, with no lamp shining
   on the LEDs.
   Held by hand works too: a video held by hand, with the four LEDs
   about 12 pixels apart in the reader's pictures, gave 20 of its 28
   whole texts and none wrong. Something firm gives more.
3. If the camera can lock its exposure and focus (on most phones, a long
   press on the LEDs in the picture), lock them.
4. Start recording and do not touch the phone or the board for 60
   seconds. A minute holds two or three of the joint flashes and about
   ten texts on each LED; 45 seconds is the least that works, since a
   shorter video may hold no whole joint flash.
5. Stop, and put the video file as the phone saved it, without editing
   or trimming it, into the shared folder. Please say which phone it was
   and the frame rate chosen.

## From the video to the texts

This runs on the build host. It uses the FFmpeg already installed there,
`/usr/bin/ffmpeg` (Ubuntu's package, 6.1.1),
so nothing is downloaded:

    bazel run //ledcam:video -- VIDEO WORKDIR

WORKDIR is a new directory, and may be deleted once the texts are read.
It holds a colour picture of at most 640 pixels either way for each
picture of the video, 640 by 360 for a phone's 16:9, 690 KB, held
sideways or upright: 60 s at 30 a second is 1,800 pictures, about
1.25 GB, and at 60 a second twice that.

The script turns every picture of the video into a colour PPM file, with
nothing added or dropped, and takes each picture's time as the video
stores it, in the same pass, since phones record at a rate that varies.
Then it runs the reader with those times. The reader follows the
picture, as a phone held by hand moves it, and finds the LEDs by their
calibration in grey, red, green or blue, whichever shows it best; a red
LED is often white in the middle on a phone, and stands out in red. It
says which tile and plane it read by. On a video of 39 s at 30 a second
it takes about a minute and a half, and twice that and more on a longer
or faster video; it prints a line as it goes. Then the script prints
what each LED said, for example `L2 0aL2 0bL2 0c`, and the reader
prints how many frames it read, lost and found bad on each line.

The video worked when each LED's texts carry its own digit, and their
counts go up by one, or by the number the reader says it lost.
The first text on a line may have any count, since the video starts
wherever the board happens to be; texts sent before the reader's first
good frame on a line are not counted as lost.

## A board with the text code

A board of the text code (issue 2282) shows the round instead of four
lines, and the reader writes each text it read to `WORKDIR/out/text<n>.bin`,
by the text's number, with `text<n>.places`, which of its groups were
read; a group is read only if its check passes. The script prints each
text on one line. The bytes come from a video, so only printable ASCII is
printed as it is: any other byte, line ends and the backslash too, is
printed as `\xNN`, and a byte of a group not read as `\??`. The text's
file holds the bytes as read, a group not read as zeros.

A text typed on the host design shows from the next round, and a round
is the time the host names in its answer; a video that runs at least a
round past that answer holds every group of it once. Record at least two
rounds past it: then each group is there twice, and a group lost in one
copy, as where the phone's exposure has drifted, is read from the other.
