import { useEffect, useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";

export type AgentQuestion = {
  id: string;
  header: string;
  question: string;
  options?: { label: string; description: string }[] | null;
  is_other: boolean;
  is_secret: boolean;
};

export type AgentQuestionRequest = { request_id: string; questions: AgentQuestion[] };

/** Renders provider questions as plain text. Answers are sent only on submit. */
export function AgentQuestionnaire({ request, onAnswer, onCancel, busy = false }: {
  request: AgentQuestionRequest;
  onAnswer: (answers: Record<string, string[]>) => Promise<void>;
  onCancel: () => void;
  busy?: boolean;
}) {
  const [choices, setChoices] = useState<Map<string, string>>(() => new Map());
  const [text, setText] = useState<Map<string, string>>(() => new Map());
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState(false);
  useEffect(() => { setChoices(new Map()); setText(new Map()); setError(false); }, [request.request_id]);

  const answerFor = (question: AgentQuestion): string => {
    const options = question.options ?? [];
    const choice = choices.get(question.id) ?? "";
    if (choice.startsWith("choice:")) return options[Number(choice.slice(7))]?.label ?? "";
    if (!options.length || choice === "other") {
      const answer = text.get(question.id) ?? "";
      return question.is_secret ? answer : answer.trim();
    }
    return "";
  };
  const ready = request.questions.length > 0 && request.questions.every(question => answerFor(question).length > 0);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!ready || busy || submitting) return;
    setSubmitting(true);
    setError(false);
    const answers: Record<string, string[]> = Object.create(null) as Record<string, string[]>;
    for (const question of request.questions) answers[question.id] = [answerFor(question)];
    try {
      await onAnswer(answers);
      setChoices(new Map());
      setText(new Map());
    } catch { setError(true); }
    finally { setSubmitting(false); }
  }

  return <form onSubmit={event => void submit(event)} className="flex flex-col gap-4 rounded-lg border bg-card p-4 text-card-foreground" aria-label="Agent questions">
    <div><p className="text-sm font-medium">The agent needs your input</p><p className="text-xs text-muted-foreground">Review each question: your answer may authorize an external action. Answers are sent only when you continue.</p></div>
    {request.questions.map((question, questionIndex) => {
      const options = question.options ?? [];
      const choice = choices.get(question.id) ?? "";
      return <fieldset key={question.id} className="flex min-w-0 flex-col gap-2" disabled={busy || submitting}>
        <legend className="text-sm font-medium">{question.header || `Question ${questionIndex + 1}`}</legend>
        <p className="text-sm text-muted-foreground">{question.question}</p>
        {options.length > 0 && <RadioGroup value={choice} onValueChange={value => setChoices(previous => new Map(previous).set(question.id, value))} aria-label={question.question}>
          {options.map((option, index) => <label key={index} className="flex cursor-pointer items-start gap-2 rounded-md border p-2 text-sm">
            <RadioGroupItem value={`choice:${index}`} /><span className="flex flex-col gap-1"><span>{option.label}</span>{option.description && <span className="text-xs text-muted-foreground">{option.description}</span>}</span>
          </label>)}
          {question.is_other && <label className="flex cursor-pointer items-center gap-2 text-sm"><RadioGroupItem value="other" />Other</label>}
        </RadioGroup>}
        {(!options.length || choice === "other") && <Input type={question.is_secret ? "password" : "text"} autoComplete="off" aria-label={`Answer: ${question.header || question.question}`} value={text.get(question.id) ?? ""} onChange={event => setText(previous => new Map(previous).set(question.id, event.target.value))} />}
      </fieldset>;
    })}
    {error && <p role="alert" className="text-sm text-destructive">Could not confirm whether the agent received your answers. Check the conversation before retrying.</p>}
    <div className="flex justify-end gap-2"><Button type="button" variant="ghost" size="sm" disabled={busy || submitting} onClick={onCancel}>Stop turn</Button><Button type="submit" size="sm" disabled={!ready || busy || submitting}>{submitting ? "Sending…" : "Continue"}</Button></div>
  </form>;
}
