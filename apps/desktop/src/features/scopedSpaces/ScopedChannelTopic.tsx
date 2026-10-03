import { anatomyProps } from "../../shared/ui/anatomy";
import { useLayoutEffect, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

/** A topic on one line: its line breaks become spaces, the way a header shows it. */
export function scopedTopicOneLine(topic: string): string {
  return topic.replace(/\s*\n+\s*/gu, " ");
}

/**
 * Whether the topic needs a click to be read in full: it has a line break the
 * header folds away, or it runs past the header's room (`clipped`).
 */
export function scopedTopicNeedsExpanding(topic: string, clipped: boolean): boolean {
  return clipped || topic.includes("\n");
}

/**
 * Whether the text in `element` is cut off at its end, kept current as the
 * header resizes and as the text changes (a layout measurement, so never part
 * of the first server-rendered markup).
 */
function useClipped(element: HTMLElement | null, text: string): boolean {
  const [clipped, setClipped] = useState(false);
  useLayoutEffect(() => {
    if (element === null) return undefined;
    const measure = () => setClipped(element.scrollWidth > element.clientWidth + 1);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [element, text]);
  return clipped;
}

/**
 * The channel's topic under its name in the header (test round 1, T29b): one
 * line, cut off with an ellipsis where the header runs out of room. A topic
 * that is cut off, or has line breaks, is a button that opens it in full,
 * with its line breaks, in a small panel; one that fits stays plain text. The
 * topic is the channel's own words, so it carries its own language.
 */
export function ScopedChannelTopic({ channelName, topic }: { channelName: string; topic: string }) {
  const { messages } = useI18n();
  const manage = messages.spaceManage;
  const line = scopedTopicOneLine(topic);
  const lang = userTextLang(topic);
  const [element, setElement] = useState<HTMLElement | null>(null);
  const clipped = useClipped(element, line);
  const text = (
    <span ref={setElement} data-scope="channel-header" data-part="topic-text" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-topic-text">
      {line}
    </span>
  );

  if (!scopedTopicNeedsExpanding(topic, clipped)) {
    return (
      <p data-scope="channel-header" data-part="topic" data-type="caption" lang={lang} className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-topic">
        {text}
      </p>
    );
  }
  return (
    <HubPopover
      label={manage.channelTopicPanelTitle(channelName)}
      title={manage.channelTopicPanelTitle(channelName)}
      size="md"
      closeLabel={messages.scopedSpaces.close}
      trigger={{
        render: (props) => (
          <button
            {...anatomyProps("button", {
...(props),
"data-scope": "channel-header",
"data-part": "topic",
"data-type": "caption",
"data-expandable": "",
"lang": lang,
"aria-label": `${line}. ${manage.channelTopicShow}`
})}
          >
            {text}
          </button>
        ),
      }}
      renderContent={() => (
        <p data-scope="channel-header" data-part="topic-full" data-type="body" lang={lang} className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-topic-full">
          {topic}
        </p>
      )}
    />
  );
}
