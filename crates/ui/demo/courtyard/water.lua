local gain = 35
if state.care > 65 then
    gain = 100 - state.care
end
return { version = 1, energy_delta = -4, care_delta = gain }
