#pragma once

#include "engine/framework/core/backend.h"

#include <memory>
#include <string>
#include <vector>

namespace chvox {

// Storyteller, Chvox's own voice to voice model. Speech goes in, and the same speech in another voice comes out. One file
// has what all of its voices share, and each voice has a small one of its own. It takes the same length every time, as the
// graphs are built for it once.
class Storyteller {
public:
    Storyteller(const std::string & file, engine::core::BackendConfig backend);
    ~Storyteller();

    // Speaks with the voice in this file from now on. It needs one before it can convert anything.
    void speak_as(const std::string & file);

    // `sound` is at 16 kHz. `pitch` is that of the new voice in hertz, 0 where there is none, for each frame of 256
    // samples at 24 kHz. Returns the sound from the frame `first` on, at 24 kHz.
    std::vector<float> convert(const std::vector<float> & sound, const std::vector<float> & pitch, size_t first);

    // The usual pitch of the voice, and how much it varies, both in octaves (log2 of hertz).
    float usual_pitch() const;
    float pitch_spread() const;

private:
    struct Shared;
    struct Voice;
    std::unique_ptr<Shared> shared_;
    std::unique_ptr<Voice> voice_;
};

}  // namespace chvox
