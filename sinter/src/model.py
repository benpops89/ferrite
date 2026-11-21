"""CongestionUNet: the copper-density prior, small enough to run in Rust.

Architecture contract (see the design doc): 3-stage encoder 24 -> 48 -> 96,
bottleneck 192 at 16x16, 3 ConvTranspose2d decoders with skip concatenation,
1x1 logit head. Only ops tract-onnx supports: Conv2d, BatchNorm2d, ReLU,
MaxPool2d, ConvTranspose2d.
"""

from __future__ import annotations

import torch
from torch import nn


class ConvBlock(nn.Module):
    def __init__(self, in_channels: int, out_channels: int) -> None:
        super().__init__()
        self.conv = nn.Conv2d(in_channels, out_channels, kernel_size=3, padding=1)
        self.norm = nn.BatchNorm2d(out_channels)
        self.act = nn.ReLU(inplace=True)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return self.act(self.norm(self.conv(x)))


class UpBlock(nn.Module):
    def __init__(self, in_channels: int, skip_channels: int, out_channels: int) -> None:
        super().__init__()
        self.up = nn.ConvTranspose2d(in_channels, out_channels, kernel_size=2, stride=2)
        self.conv = ConvBlock(out_channels + skip_channels, out_channels)

    def forward(self, x: torch.Tensor, skip: torch.Tensor) -> torch.Tensor:
        x = self.up(x)
        return self.conv(torch.cat([x, skip], dim=1))


class CongestionUNet(nn.Module):
    def __init__(self, in_channels: int = 3) -> None:
        super().__init__()
        self.enc1 = ConvBlock(in_channels, 24)
        self.enc2 = ConvBlock(24, 48)
        self.enc3 = ConvBlock(48, 96)
        self.pool = nn.MaxPool2d(2)
        self.bottleneck = ConvBlock(96, 192)
        self.dec3 = UpBlock(192, 96, 96)
        self.dec2 = UpBlock(96, 48, 48)
        self.dec1 = UpBlock(48, 24, 24)
        self.head = nn.Conv2d(24, 1, kernel_size=1)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        e1 = self.enc1(x)            # 256
        e2 = self.enc2(self.pool(e1))  # 128
        e3 = self.enc3(self.pool(e2))  # 64
        b = self.bottleneck(self.pool(e3))  # 32 -> see note
        d3 = self.dec3(b, e3)
        d2 = self.dec2(d3, e2)
        d1 = self.dec1(d2, e1)
        return self.head(d1)


def count_parameters(model: nn.Module) -> int:
    return sum(p.numel() for p in model.parameters() if p.requires_grad)


def dice_loss(logits: torch.Tensor, target: torch.Tensor, eps: float = 1e-6) -> torch.Tensor:
    """Soft Dice loss on probabilities produced from logits."""
    probs = torch.sigmoid(logits)
    intersection = (probs * target).sum()
    union = probs.sum() + target.sum()
    return 1.0 - (2.0 * intersection + eps) / (union + eps)


def combined_loss(logits: torch.Tensor, target: torch.Tensor) -> torch.Tensor:
    return nn.functional.binary_cross_entropy_with_logits(logits, target) + dice_loss(
        logits, target
    )


def dihedral_batch(
    x: torch.Tensor, y: torch.Tensor, generator: torch.Generator | None = None
) -> tuple[torch.Tensor, torch.Tensor]:
    """One of the 8 D4 transforms, applied identically to input and target."""
    k = int(torch.randint(0, 4, (1,), generator=generator))
    flip = bool(torch.randint(0, 2, (1,), generator=generator))
    x = torch.rot90(x, k, dims=(2, 3))
    y = torch.rot90(y, k, dims=(2, 3))
    if flip:
        x = torch.flip(x, dims=(3,))
        y = torch.flip(y, dims=(3,))
    return x, y
