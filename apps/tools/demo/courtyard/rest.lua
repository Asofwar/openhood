local gain = 20
if state.energy > 80 then
    gain = 100 - state.energy
end
return { version = 1, energy_delta = gain }
