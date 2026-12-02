// Reading a barcode with the camera (design S14 B7, "camera button beside the scan box"): the back camera's picture,
// read a few times a second until a code is found; the code goes in as if it had been scanned.

import { useEffect, useRef, useState } from "react";
import { errorMessage, t as tr, isolate } from "@ferrum/client";
import { Alert, Dialog } from "@ferrum/kit";
import { reader } from "./devices/camera";

export default function CameraDialog({ onCode, onClose }: { onCode: (code: string) => void; onClose: () => void }) {
  const video = useRef<HTMLVideoElement>(null);
  const [problem, setProblem] = useState<string | null>(null);
  useEffect(() => {
    let stopped = false;
    let stream: MediaStream | null = null;
    void (async () => {
      try {
        const read = await reader();
        stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment" } });
        if (stopped) return;
        const v = video.current!;
        v.srcObject = stream;
        await v.play();
        const canvas = document.createElement("canvas");
        const g = canvas.getContext("2d", { willReadFrequently: true })!;
        while (!stopped) {
          if (v.videoWidth) {
            canvas.width = v.videoWidth;
            canvas.height = v.videoHeight;
            g.drawImage(v, 0, 0);
            const codes = await read(g.getImageData(0, 0, canvas.width, canvas.height));
            if (codes[0] && !stopped) return onCode(codes[0]);
          }
          await new Promise((r) => setTimeout(r, 250));
        }
      } catch (e) {
        setProblem((e as { name?: string }).name === "NotAllowedError" ? tr("The camera was not allowed. Type or scan the code instead.") : errorMessage(e));
      }
    })();
    return () => {
      stopped = true;
      stream?.getTracks().forEach((t) => t.stop());
    };
  }, [onCode]);
  return (
    <Dialog open onClose={onClose} title={tr("Scan with the camera")}>
      {problem ? <Alert tone="error">{isolate(problem)}</Alert> : <video ref={video} className="pos-camera" muted playsInline aria-label={tr("The camera's picture")} />}
    </Dialog>
  );
}
