import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { CallAudioNoticeView } from "./CallAudioNotice";
import { callAudioNoticeState } from "./callAudioNoticeModel";

// 2026-12-23 (0.0.2): a call whose microphone did not open closed the whole chat view.
it.each(["unsupported_format", "device_busy", "device_unavailable", "audio_failed"])(
  "a call whose audio fails with %s shows its notice with both ways out",
  (mediaError) => {
    const notice = callAudioNoticeState({ mediaError, deviceState: "lost" }, false)!;
    const markup = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <CallAudioNoticeView notice={notice} retrying={false} />
      </I18nProvider>,
    );
    expect(markup).toContain('data-call-part="audio-retry"');
    expect(markup).toMatch(/<button[^>]*data-call-part="audio-settings"/);
  },
);
