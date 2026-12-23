"""Jeden trénovací job (docs/09): `python -m golem_trainer.worker <složka jobu>`.

Složka obsahuje `job.json` (schemas/training-job.schema.json), `train.jsonl` a `val.jsonl`. Průběh
se připisuje do `events.jsonl`, po řádku na událost. Soubor `stop` ve složce job slušně zastaví.
Přerušený job naváže na poslední checkpoint.

Řádky dat: SFT {"prompt": [zprávy], "completion": [zprávy]}, DPO {"prompt", "chosen", "rejected"}.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

# Transformers by si jinak při načtení modelu stáhly z Hugging Face cizí kód (hub kernels) a spustily ho.
os.environ["USE_HUB_KERNELS"] = "NO"


class Log:
    def __init__(self, directory: Path):
        self.path = directory / "events.jsonl"
        self.started = time.time()

    def __call__(self, kind: str, **data) -> None:
        row = {"kind": kind, "t": round(time.time() - self.started, 1), **data}
        with self.path.open("a", encoding="utf-8") as f:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")


def read_rows(path: Path) -> list[dict]:
    if not path.is_file():
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def target_modules(kind: str):
    return {
        "attention": ["q_proj", "k_proj", "v_proj", "o_proj"],
        "attention+mlp": ["q_proj", "k_proj", "v_proj", "o_proj", "gate_proj", "up_proj", "down_proj"],
        "all_linear": "all-linear",
    }[kind]


def progress_callback(log: Log, directory: Path):
    import torch
    from transformers import TrainerCallback

    class Progress(TrainerCallback):
        def on_log(self, args, state, control, logs=None, **kw):
            logs = logs or {}
            passed = time.time() - self.begin
            left = passed / max(state.global_step - self.first, 1) * (state.max_steps - state.global_step)
            if "loss" in logs:
                log("train.progress", step=state.global_step, total=state.max_steps, loss=round(logs["loss"], 4),
                    lr=logs.get("learning_rate"), grad_norm=logs.get("grad_norm"), eta_s=round(left),
                    vram_mib=torch.cuda.max_memory_reserved() // 2**20)
                if logs["loss"] != logs["loss"]:
                    raise RuntimeError("loss je NaN, trénink se rozpadl (zkus menší learning_rate)")
            elif "eval_loss" in logs:
                log("train.eval", step=state.global_step, eval_loss=round(logs["eval_loss"], 4))

        def on_train_begin(self, args, state, control, **kw):
            self.begin, self.first = time.time(), state.global_step

        def on_step_end(self, args, state, control, **kw):
            if (directory / "stop").exists():
                control.should_save = True
                control.should_training_stop = True
            return control

    return Progress()


def train(directory: Path, job: dict, log: Log) -> bool:
    """Natrénuje adaptér (nebo celý model). `False` = zastaveno uživatelem."""
    import torch
    from datasets import Dataset
    from peft import LoraConfig
    from transformers import AutoModelForCausalLM, AutoTokenizer, BitsAndBytesConfig, EarlyStoppingCallback

    hyper, lora = job.get("hyper", {}), job.get("lora", {})
    method = job["method"]
    seed = hyper.get("seed", 42)
    tok = AutoTokenizer.from_pretrained(job["base_model"])
    quant = None
    if method == "qlora" or hyper.get("precision") == "nf4":
        quant = BitsAndBytesConfig(load_in_4bit=True, bnb_4bit_quant_type="nf4", bnb_4bit_use_double_quant=True,
                                   bnb_4bit_compute_dtype=torch.bfloat16)
    model = AutoModelForCausalLM.from_pretrained(job["base_model"], dtype=torch.bfloat16, quantization_config=quant, device_map={"": 0})
    model.config.use_cache = False
    log("model.loaded", params=sum(p.numel() for p in model.parameters()), vram_mib=torch.cuda.memory_reserved() // 2**20)

    preference = method in ("dpo",)
    def rows(name):
        out = read_rows(directory / name)
        for r in out:
            r["chat_template_kwargs"] = {"enable_thinking": False}
        return Dataset.from_list(out) if out else None

    data, val = rows("train.jsonl"), rows("val.jsonl")
    if data is None:
        raise RuntimeError("train.jsonl je prázdný")
    batch = hyper.get("batch_size", 4)
    accum = hyper.get("grad_accum", 1)
    steps_epoch = max(len(data) // (batch * accum), 1)
    every = max(steps_epoch // 2, 1)
    common = dict(
        output_dir=str(directory / "checkpoints"), num_train_epochs=hyper.get("epochs", 3), max_steps=hyper.get("max_steps", -1),
        per_device_train_batch_size=batch, per_device_eval_batch_size=batch, gradient_accumulation_steps=accum,
        learning_rate=hyper.get("learning_rate", 2e-4), lr_scheduler_type=hyper.get("scheduler", "cosine"),
        warmup_steps=max(int(steps_epoch * hyper.get("epochs", 3) * hyper.get("warmup_ratio", 0.05)), 1),
        optim=hyper.get("optimizer", "adamw_torch"), bf16=True, seed=seed, max_length=hyper.get("max_seq_len", 1024),
        gradient_checkpointing=hyper.get("gradient_checkpointing", True), gradient_checkpointing_kwargs={"use_reentrant": False},
        logging_steps=max(steps_epoch // 20, 1), report_to=[], save_strategy="steps", save_steps=every, save_total_limit=2,
        eval_strategy="steps" if val is not None else "no", eval_steps=every, load_best_model_at_end=val is not None,
        metric_for_best_model="eval_loss" if val is not None else None, greater_is_better=False if val is not None else None,
        dataloader_num_workers=0,
    )
    peft = None if method == "full" else LoraConfig(
        r=lora.get("r", 16), lora_alpha=lora.get("alpha", 32), lora_dropout=lora.get("dropout", 0.0),
        target_modules=target_modules(job.get("target_modules", "attention+mlp")), use_dora=method == "dora", task_type="CAUSAL_LM")
    callbacks = [progress_callback(log, directory)]
    if val is not None:
        callbacks.append(EarlyStoppingCallback(early_stopping_patience=job.get("patience", 3)))
    if preference:
        from trl import DPOConfig, DPOTrainer
        trainer = DPOTrainer(model=model, args=DPOConfig(**common), train_dataset=data, eval_dataset=val, processing_class=tok, peft_config=peft, callbacks=callbacks)
    else:
        from trl import SFTConfig, SFTTrainer
        trainer = SFTTrainer(model=model, args=SFTConfig(packing=hyper.get("packing", False), **common), train_dataset=data, eval_dataset=val, processing_class=tok, peft_config=peft, callbacks=callbacks)
    # neúplný checkpoint (přerušený zápis) nemá trainer_state.json
    done = sorted((p for p in (directory / "checkpoints").glob("checkpoint-*") if (p / "trainer_state.json").is_file()), key=lambda p: int(p.name.split("-")[1]))
    result = trainer.train(resume_from_checkpoint=str(done[-1]) if done else None)
    if (directory / "stop").exists():
        log("train.stopped", step=trainer.state.global_step)
        return False
    trainer.save_model(str(directory / "adapter"))
    tok.save_pretrained(str(directory / "adapter"))
    log("train.finished", step=trainer.state.global_step, loss=round(result.training_loss, 4), best_eval_loss=trainer.state.best_metric,
        vram_mib=torch.cuda.max_memory_reserved() // 2**20, rows=len(data), tok_s=round(result.metrics.get("train_tokens_per_second", 0)) or None)
    return True


def merge(directory: Path, job: dict) -> Path:
    """Sloučí adaptér do vah základu (na CPU, ať se nezaokrouhluje ve 4 bitech)."""
    import torch
    from transformers import AutoModelForCausalLM, AutoTokenizer

    out = directory / "merged"
    if job["method"] == "full":
        return directory / "adapter"
    from peft import PeftModel
    base = AutoModelForCausalLM.from_pretrained(job["base_model"], dtype=torch.bfloat16, device_map="cpu")
    PeftModel.from_pretrained(base, str(directory / "adapter")).merge_and_unload().save_pretrained(str(out))
    AutoTokenizer.from_pretrained(str(directory / "adapter")).save_pretrained(str(out))
    return out


def run_tool(args: list[str], log: Log) -> None:
    p = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if p.returncode:
        raise RuntimeError(f"{Path(args[0]).name} skončil s chybou {p.returncode}: {(p.stderr or p.stdout)[-1500:]}")


def export(directory: Path, job: dict, tools: dict, log: Log) -> None:
    """GGUF pro llama.cpp: sloučený a kvantizovaný model, nebo samotný adaptér."""
    kind = job.get("export", "merged_gguf")
    if kind == "adapter":
        return
    convert = Path(tools["convert"])
    if kind == "gguf_lora":
        run_tool([sys.executable, str(convert / "convert_lora_to_gguf.py"), str(directory / "adapter"), "--outfile", str(directory / "adapter.gguf"), "--outtype", "f16"], log)
        log("export.finished", file="adapter.gguf", bytes=(directory / "adapter.gguf").stat().st_size)
        return
    merged = merge(directory, job)
    to_gguf(merged, directory / "model.gguf", job.get("quantization", "q8_0"), tools, log)
    if merged.name == "merged":
        shutil.rmtree(merged, ignore_errors=True)
    log("export.finished", file="model.gguf", bytes=(directory / "model.gguf").stat().st_size)


def to_gguf(source: Path, out: Path, quantization: str, tools: dict, log: Log) -> None:
    script = str(Path(tools["convert"]) / "convert_hf_to_gguf.py")
    if quantization in ("f16", "bf16", "q8_0"):
        run_tool([sys.executable, script, str(source), "--outfile", str(out), "--outtype", quantization], log)
        return
    half = out.with_suffix(".bf16.gguf")
    run_tool([sys.executable, script, str(source), "--outfile", str(half), "--outtype", "bf16"], log)
    run_tool([tools["quantize"], str(half), str(out), quantization.upper()], log)
    half.unlink()


def convert_base(model: str, out: Path, quantization: str, tools: dict) -> None:
    """Původní model z Hugging Face do GGUF (měří se proti němu)."""
    from huggingface_hub import snapshot_download

    source = snapshot_download(model, allow_patterns=["*.json", "*.safetensors", "*.txt", "*.jinja"])
    to_gguf(Path(source), out, quantization, tools, lambda *a, **k: None)


def model_info(model: str) -> dict:
    """Velikost a rozměry modelu z hlaviček, bez stahování vah."""
    from huggingface_hub import get_safetensors_metadata, model_info as hub_info
    from transformers import AutoConfig

    c = AutoConfig.from_pretrained(model)
    c = getattr(c, "text_config", c)
    card = hub_info(model).card_data
    return {"params": sum(get_safetensors_metadata(model).parameter_count.values()), "hidden": c.hidden_size,
            "layers": c.num_hidden_layers, "vocab": c.vocab_size, "license": card.get("license") if card else None}


def main() -> int:
    if sys.argv[1] == "--info":
        Path(sys.argv[3]).write_text(json.dumps(model_info(sys.argv[2])), encoding="utf-8")
        return 0
    if sys.argv[1] == "--download":
        if not Path(sys.argv[2]).is_dir():
            from huggingface_hub import snapshot_download
            snapshot_download(sys.argv[2], allow_patterns=["*.json", "*.safetensors", "*.txt", "*.model", "*.jinja"])
        return 0
    if sys.argv[1] == "--convert":
        convert_base(sys.argv[2], Path(sys.argv[3]), sys.argv[4], json.loads(Path(sys.argv[5]).read_text(encoding="utf-8")))
        return 0
    directory = Path(sys.argv[1]).resolve()
    job = json.loads((directory / "job.json").read_text(encoding="utf-8"))
    tools = json.loads((directory / "tools.json").read_text(encoding="utf-8"))
    log = Log(directory)
    try:
        import torch
        if not torch.cuda.is_available():
            raise RuntimeError("PyTorch nevidí grafiku")
        limit = job.get("vram_limit_mib")
        if limit:
            torch.cuda.set_per_process_memory_fraction(min(limit * 2**20 / torch.cuda.get_device_properties(0).total_memory, 1.0))
        if not (directory / "adapter").is_dir():
            log("train.started", torch=torch.__version__, gpu=torch.cuda.get_device_name(0))
            if not train(directory, job, log):
                return 3
        # grafika už není potřeba, může se vrátit hlavnímu modelu
        log("train.gpu_free")
        torch.cuda.empty_cache()
        export(directory, job, tools, log)
        log("job.finished")
        return 0
    except Exception as e:  # noqa: BLE001 – důvod patří do průběhu, ne jen do konzole
        text = f"{type(e).__name__}: {e}"
        if "out of memory" in text.lower():
            text = "nedostatek VRAM: zmenši batch_size, max_seq_len nebo použij qlora"
        log("job.failed", error=text[:1500])
        raise


if __name__ == "__main__":
    sys.exit(main())
