package app.termchat;

import android.os.SharedMemory;

interface IDecoderService {
    int[] decodeShared(in SharedMemory input, long maxPixels, in SharedMemory output);

    /** ADR-107: a new video; its pictures go to output. */
    void videoStart(in SharedMemory output);

    /** One picture: 1 = 640 x 360 and 2 = 352 x 288 are in output, 0 = it cannot be shown. */
    int video(int step, in byte[] slice);
}
