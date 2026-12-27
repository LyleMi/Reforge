export interface PlaygroundScenarioCopy {
  habit: string;
  title: string;
  change: string;
  setup: string;
  task: string;
  chose: string;
  expects: string;
  observed: string;
  explanation: string;
  context: string;
}

export interface PlaygroundScenario {
  language: string;
  analysis: string;
  rule: string;
  visualization: string;
  beforeFiles: string[];
  afterFiles: string[];
  contextFiles: string[];
  entry: string;
  relationships?: [string, string][];
  en: PlaygroundScenarioCopy;
  "zh-CN": PlaygroundScenarioCopy;
}

export declare const copy: Record<string, Record<string, string>>;
export declare const scenarios: Record<string, PlaygroundScenario>;
